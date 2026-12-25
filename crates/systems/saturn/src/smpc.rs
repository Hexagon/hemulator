//! SMPC: controllers, clock, settings memory, and resets of other chips
//!
//! The microcontroller's program is not emulated, but what its commands do.

use emu_core::serde_state::big_array;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Buttons of a controller, as bits of the two bytes that it sends
pub mod button {
    pub const RIGHT: u16 = 1 << 15;
    pub const LEFT: u16 = 1 << 14;
    pub const DOWN: u16 = 1 << 13;
    pub const UP: u16 = 1 << 12;
    pub const START: u16 = 1 << 11;
    pub const A: u16 = 1 << 10;
    pub const C: u16 = 1 << 9;
    pub const B: u16 = 1 << 8;
    pub const R: u16 = 1 << 7;
    pub const X: u16 = 1 << 6;
    pub const Y: u16 = 1 << 5;
    pub const Z: u16 = 1 << 4;
    pub const L: u16 = 1 << 3;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadKind {
    /// Control Pad with digital buttons
    Digital,
    /// 3D Control Pad in the analog mode
    Analog,
}

/// A controller, with the state of its buttons
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Pad {
    pub kind: PadKind,
    /// Pressed buttons, see [`button`]
    pub buttons: u16,
    /// Stick: 0 is left or up, 0x80 the center
    pub stick: [u8; 2],
    /// Right and left trigger
    pub triggers: [u8; 2],
}

impl Pad {
    pub fn new(kind: PadKind) -> Self {
        Self {
            kind,
            buttons: 0,
            stick: [0x80; 2],
            triggers: [0; 2],
        }
    }

    /// The bytes for a peripheral report: kind and size, then the data
    fn report(&self) -> Vec<u8> {
        let [high, low] = (!self.buttons).to_be_bytes();
        match self.kind {
            PadKind::Digital => vec![0x02, high, low | 7],
            PadKind::Analog => {
                let ([x, y], [r, l]) = (self.stick, self.triggers);
                vec![0x16, high, low | 7, x, y, r, l]
            }
        }
    }
}

/// What a command does outside of the SMPC
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    SlaveOn,
    SlaveOff,
    SoundOn,
    SoundOff,
    ResetSystem,
    /// Change of the clock, to the one of the 352 (true) or 320 mode
    ChangeClock(bool),
    Nmi,
    Interrupt,
}

/// Bits of the status register
mod status {
    pub const FIRST: u8 = 0x40;
    pub const PERIPHERAL: u8 = 0x80;
    pub const MORE: u8 = 0x20;
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Smpc {
    inputs: [u8; 7],
    #[serde(with = "big_array")]
    outputs: [u8; 32],
    status: u8,
    /// Status flag: a command is executed
    busy: bool,
    command: Option<u8>,
    /// Clock cycles until the command is done
    time: u32,
    /// Peripheral data that follows after "continue"
    peripheral_data: VecDeque<u8>,
    /// INTBACK has more to send
    waiting: bool,
    settings: [u8; 4],
    /// Seconds since 1970, in local time
    clock: i64,
    clock_fraction: u32,
    reset_disabled: bool,
    slave_on: bool,
    sound_on: bool,
    clock_352: bool,
    pub region: u8,
    pub pads: [Option<Pad>; 2],
    /// Directly controlled ports: data, directions, and which are used
    port_data: [u8; 2],
    port_directions: [u8; 2],
    direct: u8,
}

impl Smpc {
    pub fn new(clock: i64) -> Self {
        Self {
            inputs: [0; 7],
            outputs: [0; 32],
            status: 0,
            busy: false,
            command: None,
            time: 0,
            peripheral_data: VecDeque::new(),
            waiting: false,
            settings: [0; 4],
            clock,
            clock_fraction: 0,
            reset_disabled: true,
            slave_on: false,
            sound_on: false,
            clock_352: false,
            region: 4,
            pads: [Some(Pad::new(PadKind::Digital)), None],
            port_data: [0; 2],
            port_directions: [0; 2],
            direct: 0,
        }
    }

    /// Reset the chip. Settings, clock and controllers stay.
    pub fn reset(&mut self) {
        *self = Self {
            settings: self.settings,
            clock: self.clock,
            region: self.region,
            pads: self.pads,
            ..Self::new(0)
        };
    }

    /// Set the clock, in seconds since 1970.
    pub fn set_seconds(&mut self, seconds: i64) {
        self.clock = seconds;
        self.clock_fraction = 0;
    }

    pub fn slave_on(&self) -> bool {
        self.slave_on
    }

    // --- Registers ---

    pub fn read(&self, offset: u32) -> u8 {
        match offset & 0x7F {
            offset @ 0x21..=0x5F => self.outputs[(offset as usize - 0x21) / 2],
            0x61 => self.status,
            0x63 => self.busy as u8,
            0x75 => self.read_port(0),
            0x77 => self.read_port(1),
            _ => 0,
        }
    }

    pub fn write(&mut self, offset: u32, val: u8) {
        match offset & 0x7F {
            offset @ 0x01..=0x0D => {
                self.inputs[(offset as usize - 1) / 2] = val;
                if offset == 1 && self.waiting {
                    if val & 0x40 != 0 {
                        // Break
                        self.waiting = false;
                        self.peripheral_data.clear();
                        self.status &= 0x0F;
                    } else if val & 0x80 != 0 {
                        // Continue
                        self.waiting = false;
                        self.command = Some(0x10);
                        self.time = 7000;
                    }
                }
            }
            0x1F => {
                self.command = Some(val);
                self.waiting = false;
                self.time = match val {
                    // The clock change waits for the blanking
                    0x0E | 0x0F => 100_000,
                    0x10 => 8000,
                    _ => 1500,
                };
            }
            0x63 => self.busy = true,
            0x75 => self.port_data[0] = val,
            0x77 => self.port_data[1] = val,
            0x79 => self.port_directions[0] = val,
            0x7B => self.port_directions[1] = val,
            0x7D => self.direct = val,
            _ => {}
        }
    }

    /// Port under direct control: TH and TR select four buttons of a pad.
    fn read_port(&self, port: usize) -> u8 {
        let directions = self.port_directions[port];
        let driven = self.port_data[port] & directions;
        let mut input = 0x7F;
        if self.direct >> port & 1 != 0 {
            if let Some(pad) = &self.pads[port] {
                let buttons = !pad.buttons;
                // Lines without a driver are high
                let select = driven | !directions;
                let nibble = match select >> 5 & 3 {
                    // TH and TR high: L, and the kind
                    3 => ((buttons >> 3 & 1) as u8) << 3 | 4,
                    // Only TR: right, left, down, up
                    1 => (buttons >> 12) as u8,
                    // Only TH: start, A, C, B
                    2 => (buttons >> 8) as u8 & 15,
                    // R, X, Y, Z
                    _ => (buttons >> 4) as u8 & 15,
                };
                // TL answers TR
                input = 0x70 | nibble & 15;
            }
        }
        driven | input & !directions & 0x7F
    }

    // --- Commands ---

    /// Let time pass. Returns what a finished command does.
    pub fn advance(&mut self, cycles: u32, clock_hz: u32) -> Option<Action> {
        self.clock_fraction += cycles;
        if self.clock_fraction >= clock_hz {
            self.clock_fraction -= clock_hz;
            self.clock += 1;
        }
        self.command?;
        self.time = self.time.saturating_sub(cycles);
        if self.time > 0 {
            return None;
        }
        let command = self.command.take()?;
        let action = self.execute(command);
        self.outputs[31] = command;
        self.busy = false;
        action
    }

    fn execute(&mut self, command: u8) -> Option<Action> {
        match command {
            0x02 => {
                self.slave_on = true;
                Some(Action::SlaveOn)
            }
            0x03 => {
                self.slave_on = false;
                Some(Action::SlaveOff)
            }
            0x06 => {
                self.sound_on = true;
                Some(Action::SoundOn)
            }
            0x07 => {
                self.sound_on = false;
                Some(Action::SoundOff)
            }
            0x0D => Some(Action::ResetSystem),
            0x0E | 0x0F => {
                self.clock_352 = command == 0x0E;
                self.slave_on = false;
                Some(Action::ChangeClock(self.clock_352))
            }
            0x10 => self.report(),
            0x16 => {
                self.set_clock();
                None
            }
            0x17 => {
                self.settings.copy_from_slice(&self.inputs[..4]);
                None
            }
            0x18 => Some(Action::Nmi),
            0x19 | 0x1A => {
                self.reset_disabled = command == 0x1A;
                None
            }
            // Master on, CD on and off, and unknown commands
            _ => None,
        }
    }

    /// INTBACK: report the status, and then the controllers.
    fn report(&mut self) -> Option<Action> {
        let continued = self.inputs[0] & 0x80 != 0 && !self.peripheral_data.is_empty();
        let wants_peripherals = self.inputs[1] & 8 != 0;
        // The modes of the ports are repeated in the status
        let modes = self.inputs[1] >> 4;
        if !continued && self.inputs[0] == 1 {
            self.report_status();
            self.status = status::FIRST | 0x0F;
            if wants_peripherals {
                self.status |= status::MORE;
                self.collect_peripherals();
                self.waiting = true;
            }
            return Some(Action::Interrupt);
        }
        let mut first = 0;
        if !continued {
            if !wants_peripherals {
                return None;
            }
            self.collect_peripherals();
            first = status::FIRST;
        }
        for output in &mut self.outputs {
            *output = self.peripheral_data.pop_front().unwrap_or(0xFF);
        }
        self.status = status::PERIPHERAL | first | modes;
        self.waiting = !self.peripheral_data.is_empty();
        if self.waiting {
            self.status |= status::MORE;
        }
        Some(Action::Interrupt)
    }

    fn collect_peripherals(&mut self) {
        self.peripheral_data.clear();
        let modes = self.inputs[1] >> 4;
        for (port, pad) in self.pads.iter().enumerate() {
            // Mode 3 skips the port
            if modes >> (port * 2) & 3 == 3 {
                continue;
            }
            match pad {
                Some(pad) => {
                    self.peripheral_data.push_back(0xF1);
                    self.peripheral_data.extend(pad.report());
                }
                None => self.peripheral_data.push_back(0xF0),
            }
        }
    }

    fn report_status(&mut self) {
        // Time and settings are valid. Without settings the BIOS asks for them.
        self.outputs[0] = 0x80 | (self.reset_disabled as u8) << 6;
        let clock = calendar(self.clock);
        self.outputs[1..8].copy_from_slice(&clock);
        self.outputs[8] = 0;
        self.outputs[9] = self.region;
        // Clock, NMI of the master, and sound reset lines
        self.outputs[10] = 0x34 | (self.clock_352 as u8) << 6 | !self.sound_on as u8;
        self.outputs[11] = 0;
        self.outputs[12..16].copy_from_slice(&self.settings);
        self.outputs[16..31].fill(0xFF);
    }

    /// SETTIME: year with four digits, day of the week and month, day, hour,
    /// minute and second in BCD
    fn set_clock(&mut self) {
        let bcd = |val: u8| (val >> 4) as i64 * 10 + (val & 15) as i64;
        let year = bcd(self.inputs[0]) * 100 + bcd(self.inputs[1]);
        let month = self.inputs[2] & 15;
        let days = days_from_date(year, month as i64, bcd(self.inputs[3]));
        self.clock = days * 86_400
            + bcd(self.inputs[4]) * 3600
            + bcd(self.inputs[5]) * 60
            + bcd(self.inputs[6]);
        self.clock_fraction = 0;
    }
}

/// Year (four digits in two bytes), day of the week and month, day, hour,
/// minute, second in BCD
fn calendar(seconds: i64) -> [u8; 7] {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let (year, month, day) = date_from_days(days);
    let bcd = |val: i64| (((val / 10) << 4) | (val % 10)) as u8;
    // 1 January 1970 was a Thursday; Sunday is 0
    let weekday = (days + 4).rem_euclid(7);
    [
        bcd(year / 100),
        bcd(year % 100),
        (weekday << 4 | month) as u8,
        bcd(day),
        bcd(time / 3600),
        bcd(time / 60 % 60),
        bcd(time % 60),
    ]
}

/// Days since 1970. The year starts in March, so that the leap day is the last.
pub fn days_from_date(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year
        - 719_468
}

pub fn date_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day_of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (era * 400 + year + (month <= 2) as i64, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(smpc: &mut Smpc, command: u8) -> Option<Action> {
        smpc.write(0x63, 1);
        smpc.write(0x1F, command);
        assert_eq!(smpc.read(0x63), 1);
        (0..200).find_map(|_| smpc.advance(1000, 28_636_360))
    }

    #[test]
    fn dates() {
        assert_eq!(days_from_date(1970, 1, 1), 0);
        for days in (0..40_000).step_by(17) {
            let (year, month, day) = date_from_days(days);
            assert_eq!(days_from_date(year, month, day), days);
        }
        // Saturday, 1994-11-22 was the release in Japan (a Tuesday)
        let seconds = days_from_date(1994, 11, 22) * 86_400 + 3661;
        assert_eq!(
            calendar(seconds),
            [0x19, 0x94, 0x2B, 0x22, 0x01, 0x01, 0x01]
        );
    }

    #[test]
    fn sets_the_clock() {
        let mut smpc = Smpc::new(0);
        for (i, val) in [0x20, 0x00, 0x22, 0x29, 0x23, 0x59, 0x58]
            .into_iter()
            .enumerate()
        {
            smpc.write(1 + i as u32 * 2, val);
        }
        command(&mut smpc, 0x16);
        smpc.write(1, 1);
        smpc.write(3, 0);
        assert_eq!(command(&mut smpc, 0x10), Some(Action::Interrupt));
        let clock: Vec<u8> = (0..7).map(|i| smpc.read(0x23 + i * 2)).collect();
        assert_eq!(clock, [0x20, 0x00, 0x22, 0x29, 0x23, 0x59, 0x58]);
        assert_eq!(smpc.read(0x61), 0x4F);
        assert_eq!(smpc.read(0x63), 0);
    }

    #[test]
    fn reports_status_then_pads() {
        let mut smpc = Smpc::new(0);
        if let Some(pad) = &mut smpc.pads[0] {
            pad.buttons = button::A | button::L;
        }
        smpc.write(1, 1);
        smpc.write(3, 8);
        smpc.write(5, 0xF0);
        assert_eq!(command(&mut smpc, 0x10), Some(Action::Interrupt));
        assert_eq!(smpc.read(0x61), 0x6F);
        smpc.write(1, 0x81);
        let action = (0..20).find_map(|_| smpc.advance(1000, 28_636_360));
        assert_eq!(action, Some(Action::Interrupt));
        let data: Vec<u8> = (0..5).map(|i| smpc.read(0x21 + i * 2)).collect();
        assert_eq!(data, [0xF1, 0x02, 0xFB, 0xF7, 0xF0]);
        assert_eq!(smpc.read(0x61), 0x80);
    }

    #[test]
    fn direct_port() {
        let mut smpc = Smpc::new(0);
        if let Some(pad) = &mut smpc.pads[0] {
            pad.buttons = button::UP | button::START | button::Z;
        }
        smpc.write(0x7D, 1);
        smpc.write(0x79, 0x60);
        let mut read = |select: u8| {
            smpc.write(0x75, select);
            smpc.read(0x75) & 15
        };
        assert_eq!(read(0x60), 0b1100);
        assert_eq!(read(0x20), 0b1110);
        assert_eq!(read(0x40), 0b0111);
        assert_eq!(read(0x00), 0b1110);
    }
}

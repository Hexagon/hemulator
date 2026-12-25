//! Serial bus (SIO): disk drives and the cassette recorder
//!
//! The drives are emulated at the level of their commands, but with the bytes on
//! the serial line at the speed of a real drive, so programs with their own disk
//! routines work. The OS can also have a sector at once, see
//! [`crate::system`].
//!
//! A command is five bytes while the command line is low: device, command, two
//! bytes for the sector, and a checksum. The drive answers with `A` (accepted) or
//! `N`, then with `C` (complete) or `E`, and data with a checksum.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

use crate::disk::{Disk, Geometry};
use emu_core::apu::pokey::SerialByte;

pub const DRIVES: usize = 4;
/// Device number of drive 1
pub const FIRST_DRIVE: u8 = 0x31;

/// Machine cycles for a bit at 19200 bits per second
const BIT_CYCLES: u32 = 94;
/// A byte of the computer at about that speed
const BYTE_CYCLES: std::ops::RangeInclusive<u32> = 860..=1020;
/// Time until the drive accepts a command, and until it has the sector
const ACK_DELAY: u32 = 800;
const WORK_DELAY: u32 = 40_000;
/// Between the bytes of an answer
const GAP: u32 = 0;

const ACK: u8 = b'A';
const NAK: u8 = b'N';
const COMPLETE: u8 = b'C';
const ERROR: u8 = b'E';

/// What a drive does with a command
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Not a command of this drive, or no such sector
    Refuse,
    /// Send this data, which is not good if the flag is false
    Send(bool, Vec<u8>),
    /// Wait for this many bytes, for [`Drive::receive`]
    Receive(usize),
}

/// A disk drive
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Drive {
    /// It is there and turned on. It stays when the disk is taken out.
    pub connected: bool,
    #[serde(skip)]
    pub disk: Option<Disk>,
    /// Format that the program has set for the next disk
    percom: Option<Geometry>,
    /// The last operation failed
    failed: bool,
}

impl Drive {
    pub fn insert(&mut self, disk: Disk) {
        self.disk = Some(disk);
        self.connected = true;
        self.percom = None;
    }

    fn geometry(&self) -> Geometry {
        let of_disk = || self.disk.as_ref().map(Disk::geometry);
        self.percom.or_else(of_disk).unwrap_or(Geometry::SINGLE)
    }

    /// Start a command.
    pub fn execute(&mut self, command: u8, sector: u16) -> Action {
        let action = match command {
            b'S' => Action::Send(true, self.status().to_vec()),
            b'R' => {
                let Some(disk) = &self.disk else {
                    self.failed = true;
                    return Action::Send(false, vec![0; 128]);
                };
                match disk.read(sector) {
                    Some(data) => Action::Send(true, data),
                    None => Action::Refuse,
                }
            }
            b'P' | b'W' => match self.disk.as_ref().map(|d| d.sector_len(sector)) {
                Some(Some(len)) => Action::Receive(len),
                Some(None) => Action::Refuse,
                None => Action::Receive(128),
            },
            b'!' => self.format(self.geometry()),
            b'"' => self.format(Geometry::MEDIUM),
            // Configuration block of drives with double density
            b'N' => Action::Send(true, self.percom_block().to_vec()),
            b'O' => Action::Receive(12),
            _ => Action::Refuse,
        };
        self.failed = matches!(action, Action::Refuse | Action::Send(false, _));
        action
    }

    /// Data for the command; false if it could not be carried out.
    pub fn receive(&mut self, command: u8, sector: u16, data: &[u8]) -> bool {
        let ok = match command {
            b'O' => self.set_percom(data),
            _ => match &mut self.disk {
                Some(disk) => disk.write(sector, data),
                None => false,
            },
        };
        self.failed = !ok;
        ok
    }

    fn format(&mut self, geometry: Geometry) -> Action {
        let ok = match &mut self.disk {
            Some(disk) => disk.format(geometry),
            None => false,
        };
        // A list of the bad sectors
        let mut list = vec![0; geometry.sector_size];
        list[..2].fill(0xFF);
        Action::Send(ok, list)
    }

    fn status(&self) -> [u8; 4] {
        let geometry = self.geometry();
        let protected = self.disk.as_ref().is_some_and(Disk::is_write_protected);
        let mut flags = 0x10; // motor
        if self.failed {
            flags |= 0x04;
        }
        if protected {
            flags |= 0x08;
        }
        if geometry.sector_size == 256 {
            flags |= 0x20;
        } else if geometry.sectors == Geometry::MEDIUM.sectors {
            flags |= 0x80;
        }
        // Inverted status of the controller: bit 7 is for an open door
        let controller = if self.disk.is_some() { 0xFF } else { 0x7F };
        [flags, controller, 0xE0, 0x00]
    }

    fn percom_block(&self) -> [u8; 12] {
        let g = self.geometry();
        let per_track = if g.sectors == 1040 { 26 } else { 18 };
        // Standard disks have 40 tracks; others are one long track
        let (tracks, per_track) = if g.sectors == 40 * per_track {
            (40, per_track)
        } else {
            (1, g.sectors)
        };
        let [spt_high, spt_low] = (per_track as u16).to_be_bytes();
        let [size_high, size_low] = (g.sector_size as u16).to_be_bytes();
        let mfm = g.sector_size == 256 || g.sectors == 1040;
        let density = if mfm { 4 } else { 0 };
        [
            tracks, 1, spt_high, spt_low, 0, density, size_high, size_low, 0xFF, 0, 0, 0,
        ]
    }

    fn set_percom(&mut self, block: &[u8]) -> bool {
        let &[tracks, _, spt_high, spt_low, sides, _, size_high, size_low, ..] = block else {
            return false;
        };
        let per_track = u16::from_be_bytes([spt_high, spt_low]) as usize;
        let geometry = Geometry {
            sector_size: u16::from_be_bytes([size_high, size_low]) as usize,
            sectors: tracks as usize * per_track * (sides as usize + 1),
        };
        let possible = matches!(geometry.sector_size, 128 | 256 | 512)
            && (1..=0xFFFF).contains(&geometry.sectors);
        if possible {
            self.percom = Some(geometry);
        }
        possible
    }
}

/// A command whose data is on the way from the computer
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Expected {
    drive: usize,
    command: u8,
    sector: u16,
    len: usize,
}

/// The tape and its position
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Recorder {
    /// Times between level changes in microseconds
    #[serde(skip)]
    times: Vec<u32>,
    #[serde(skip)]
    file_inserted: bool,
    index: usize,
    /// Time since the last change, in microseconds times the clock rate
    elapsed: u64,
}

/// Everything on the serial bus
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SerialBus {
    pub drives: [Drive; DRIVES],
    recorder: Recorder,
    command_active: bool,
    received: Vec<u8>,
    expected: Option<Expected>,
    /// Bytes to send, each after a pause in cycles
    output: VecDeque<(u32, u8)>,
    /// Bit of the first byte in `output` that is on the line, with its start bit
    /// and stop bit. `None` during the pause.
    bit: Option<u8>,
    timer: u32,
}

impl SerialBus {
    /// Turn all devices off and on.
    pub fn power_on(&mut self) {
        let drives = std::mem::take(&mut self.drives);
        let recorder = std::mem::take(&mut self.recorder);
        *self = Self {
            drives,
            recorder,
            ..Self::default()
        };
        for drive in &mut self.drives {
            drive.connected = drive.disk.is_some();
            drive.failed = false;
            drive.percom = None;
        }
        self.recorder.index = 0;
        self.recorder.elapsed = 0;
    }

    /// Take over disks and tape, which are not in save states.
    pub fn restore_media(&mut self, old: SerialBus) {
        for (new, old) in self.drives.iter_mut().zip(old.drives) {
            new.disk = old.disk;
        }
        self.recorder.times = old.recorder.times;
        self.recorder.file_inserted = old.recorder.file_inserted;
    }

    /// Insert a tape, rewound, from [`crate::tape::parse`].
    pub fn insert_tape(&mut self, times: Vec<u32>) {
        self.recorder = Recorder {
            times,
            file_inserted: true,
            ..Recorder::default()
        };
    }

    pub fn eject_tape(&mut self) {
        self.recorder = Recorder::default();
    }

    pub fn has_tape(&self) -> bool {
        self.recorder.file_inserted
    }

    /// Run one machine cycle and return the level of the line to the computer.
    /// `command` and `motor` are true while the computer has them on.
    #[inline]
    pub fn tick(&mut self, command: bool, motor: bool, sent: Option<SerialByte>, hz: f64) -> bool {
        if let Some(byte) = sent {
            self.receive(byte);
        }
        if command != self.command_active {
            self.command_active = command;
            if command {
                self.received.clear();
                self.output.clear();
                self.bit = None;
                self.expected = None;
            } else {
                self.run_command();
            }
        }
        let mut level = true;
        if !self.output.is_empty() {
            level = self.shift_output();
        }
        if motor && !self.recorder.times.is_empty() {
            level &= self.play(hz as u64);
        }
        level
    }

    fn receive(&mut self, byte: SerialByte) {
        if !BYTE_CYCLES.contains(&byte.cycles) {
            // Another speed: the devices see garbage
            // TODO: High-speed drives, and recording on tape
            return;
        }
        if self.command_active {
            if self.received.len() < 8 {
                self.received.push(byte.data);
            }
        } else if let Some(expected) = &self.expected {
            self.received.push(byte.data);
            if self.received.len() > expected.len {
                self.finish_receive();
            }
        }
    }

    /// The command line went high again.
    fn run_command(&mut self) {
        let received = std::mem::take(&mut self.received);
        let &[device, command, low, high, sum] = received.as_slice() else {
            return;
        };
        let drive = device.wrapping_sub(FIRST_DRIVE) as usize;
        let connected = self.drives.get(drive).is_some_and(|d| d.connected);
        if !connected || checksum(&received[..4]) != sum {
            return;
        }
        let sector = u16::from_le_bytes([low, high]);
        self.timer = 0;
        match self.drives[drive].execute(command, sector) {
            Action::Refuse => self.output.push_back((ACK_DELAY, NAK)),
            Action::Send(ok, data) => {
                self.output.push_back((ACK_DELAY, ACK));
                let result = if ok { COMPLETE } else { ERROR };
                self.output.push_back((WORK_DELAY, result));
                self.output.push_back((ACK_DELAY, data[0]));
                self.output.extend(data[1..].iter().map(|&b| (GAP, b)));
                self.output.push_back((GAP, checksum(&data)));
            }
            Action::Receive(len) => {
                self.output.push_back((ACK_DELAY, ACK));
                self.expected = Some(Expected {
                    drive,
                    command,
                    sector,
                    len,
                });
            }
        }
    }

    fn finish_receive(&mut self) {
        let received = std::mem::take(&mut self.received);
        let Some(expected) = self.expected.take() else {
            return;
        };
        let (data, sum) = received.split_at(expected.len);
        self.timer = 0;
        if checksum(data) != sum[0] {
            self.output.push_back((ACK_DELAY * 2, NAK));
            return;
        }
        let drive = &mut self.drives[expected.drive];
        let ok = drive.receive(expected.command, expected.sector, data);
        self.output.push_back((ACK_DELAY * 2, ACK));
        let result = if ok { COMPLETE } else { ERROR };
        self.output.push_back((WORK_DELAY, result));
    }

    fn shift_output(&mut self) -> bool {
        let Some(&(delay, byte)) = self.output.front() else {
            return true;
        };
        self.timer += 1;
        match self.bit {
            None => {
                if self.timer <= delay {
                    return true;
                }
                self.bit = Some(0);
                self.timer = 1;
                false
            }
            Some(bit) => {
                if self.timer <= BIT_CYCLES {
                    return Self::bit_level(byte, bit);
                }
                self.timer = 1;
                if bit < 9 {
                    self.bit = Some(bit + 1);
                    return Self::bit_level(byte, bit + 1);
                }
                self.output.pop_front();
                self.bit = None;
                true
            }
        }
    }

    /// Start bit, eight data bits from the lowest, stop bit
    fn bit_level(byte: u8, bit: u8) -> bool {
        match bit {
            0 => false,
            1..=8 => byte >> (bit - 1) & 1 != 0,
            _ => true,
        }
    }

    /// Move the tape by one cycle.
    fn play(&mut self, hz: u64) -> bool {
        let recorder = &mut self.recorder;
        let Some(&time) = recorder.times.get(recorder.index) else {
            return true;
        };
        recorder.elapsed += 1_000_000;
        let end = time as u64 * hz;
        if recorder.elapsed >= end {
            recorder.elapsed -= end;
            recorder.index += 1;
        }
        recorder.index.is_multiple_of(2)
    }
}

/// Sum of the bytes with the carry added back
pub fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |sum, &byte| {
        let (sum, carry) = sum.overflowing_add(byte);
        sum + carry as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: f64 = 1_789_772.5;

    fn bus_with_disk() -> SerialBus {
        let mut bus = SerialBus::default();
        let mut disk = Disk::from_image(&Disk::blank(Geometry::SINGLE)).unwrap();
        assert!(disk.write(5, &[0x81; 128]));
        bus.drives[0].insert(disk);
        bus
    }

    fn send(bus: &mut SerialBus, command: bool, bytes: &[u8]) {
        for &data in bytes {
            let byte = SerialByte { data, cycles: 940 };
            bus.tick(command, false, Some(byte), HZ);
        }
    }

    fn command(bus: &mut SerialBus, command: &[u8; 4]) {
        bus.tick(true, false, None, HZ);
        send(bus, true, command);
        send(bus, true, &[checksum(command)]);
    }

    /// Decode what the bus sends in a number of cycles.
    fn listen(bus: &mut SerialBus, cycles: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut levels = (0..cycles).map(|_| bus.tick(false, false, None, HZ));
        while levels.any(|level| !level) {
            let mut byte = 0;
            // To the middle of the first bit, then from bit to bit
            levels.nth(BIT_CYCLES as usize / 2 - 1);
            for bit in 0..8 {
                byte |= (levels.nth(BIT_CYCLES as usize - 1).unwrap() as u8) << bit;
            }
            assert_eq!(levels.nth(BIT_CYCLES as usize - 1), Some(true));
            bytes.push(byte);
        }
        bytes
    }

    #[test]
    fn read_a_sector() {
        let mut bus = bus_with_disk();
        command(&mut bus, &[0x31, b'R', 5, 0]);
        let answer = listen(&mut bus, 200_000);
        assert_eq!(answer[..3], [ACK, COMPLETE, 0x81]);
        assert_eq!(answer.len(), 2 + 128 + 1);
        assert_eq!(answer[130], checksum(&[0x81; 128]));
    }

    #[test]
    fn write_a_sector() {
        let mut bus = bus_with_disk();
        command(&mut bus, &[0x31, b'P', 7, 0]);
        assert_eq!(listen(&mut bus, 5000), [ACK]);
        send(&mut bus, false, &[3; 128]);
        send(&mut bus, false, &[checksum(&[3; 128])]);
        assert_eq!(listen(&mut bus, 60_000), [ACK, COMPLETE]);
        let disk = bus.drives[0].disk.as_ref().unwrap();
        assert_eq!(disk.read(7).unwrap(), [3; 128]);
    }

    #[test]
    fn errors() {
        let mut bus = bus_with_disk();
        command(&mut bus, &[0x31, b'R', 0, 9]);
        assert_eq!(listen(&mut bus, 100_000), [NAK]);
        // Nobody answers for a drive that is not there, or to a bad checksum
        command(&mut bus, &[0x32, b'S', 0, 0]);
        assert!(listen(&mut bus, 100_000).is_empty());
        bus.tick(true, false, None, HZ);
        send(&mut bus, true, &[0x31, b'S', 0, 0, 0]);
        assert!(listen(&mut bus, 100_000).is_empty());
        // An empty drive answers, but has no sector
        bus.drives[0].disk = None;
        command(&mut bus, &[0x31, b'R', 1, 0]);
        assert_eq!(listen(&mut bus, 200_000)[..2], [ACK, ERROR]);
    }

    #[test]
    fn status_and_configuration() {
        let mut bus = bus_with_disk();
        let drive = &mut bus.drives[0];
        let status = Action::Send(true, vec![0x10, 0xFF, 0xE0, 0]);
        assert_eq!(drive.execute(b'S', 0), status);
        let Action::Send(true, mut block) = drive.execute(b'N', 0) else {
            panic!("no configuration");
        };
        assert_eq!(block[..8], [40, 1, 0, 18, 0, 0, 0, 128]);
        block[6] = 1;
        block[7] = 0;
        assert_eq!(drive.execute(b'O', 0), Action::Receive(12));
        assert!(drive.receive(b'O', 0, &block));
        assert!(matches!(drive.execute(b'!', 0), Action::Send(true, list) if list.len() == 256));
        let disk = drive.disk.as_ref().unwrap();
        assert_eq!(disk.geometry(), Geometry::DOUBLE);
        assert_eq!(drive.execute(b'?', 0), Action::Refuse);
    }

    #[test]
    fn tape_moves_with_the_motor() {
        let mut bus = SerialBus::default();
        bus.insert_tape(vec![10, 10, 1000]);
        assert!((0..100).all(|_| bus.tick(false, false, None, HZ)));
        let low = (0..100).filter(|_| !bus.tick(false, true, None, HZ));
        assert!((17..=19).contains(&low.count()));
        bus.power_on();
        assert!(bus.has_tape());
        assert!(bus.tick(false, true, None, HZ));
    }
}

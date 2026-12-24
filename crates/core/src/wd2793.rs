//! Western Digital WD2793 floppy disk controller (also FD1793, MB8877 and VL2793)
//!
//! The chip is emulated byte by byte: every 32 µs one passes the head of the
//! [`FloppyDrive`]. [`Wd2793::run`] catches up with the time, so it is called before
//! each access and does nothing in between.
//!
//! The system selects the drive and the side, and passes them in. Only double
//! density with a clock of 1 MHz is implemented, which 3.5 inch and 5.25 inch disks
//! with 40 or 80 tracks use.
//!
//! Reference: Western Digital *WD279X-02 Floppy Disk Formatter/Controller Family*
//! data sheet. When a write command asks for its first byte, and how long it waits
//! for that, is as measured by the openMSX project, which is less than the data sheet says.

use crate::floppy::track::{
    Cell, Crc, MarkFinder, DATA_MARK, DELETED_MARK, ID_MARK, LENGTH as REVOLUTION,
};
use crate::floppy::FloppyDrive;
use serde::{Deserialize, Serialize};

/// Time in which a byte passes the head
const BYTE_NS: u64 = 32_000;
/// Bytes that pass in a time given in ms
const fn bytes_in_ms(ms: u64) -> u64 {
    ms * 1_000_000 / BYTE_NS
}
const STEP_TIMES: [u64; 4] = [
    bytes_in_ms(6),
    bytes_in_ms(12),
    bytes_in_ms(20),
    bytes_in_ms(30),
];
const SETTLE_TIME: u64 = bytes_in_ms(30);
const INDEX_PULSE: u64 = bytes_in_ms(4);
/// The head is lifted after this time without a command
const HEAD_UNLOAD: u64 = 15 * REVOLUTION as u64;
/// Index pulses during which a sector is searched for
const SEARCH_PULSES: u8 = 5;

/// Bytes from an address to the end of the time in which its data mark has to come
const DATA_MARK_WINDOW: u8 = 43;
/// When a write command asks for the first byte, and needs it, after an address
const FIRST_REQUEST: u16 = 2;
const FIRST_DEADLINE: u16 = 10;
/// Where it starts to write: 12 zeros, the marks, and the data
const WRITE_ZEROS: u16 = 23;
const WRITE_MARKS: u16 = 35;
const WRITE_KIND: u16 = 38;

/// Bits of the status register
pub mod status {
    pub const BUSY: u8 = 0x01;
    /// Type I commands
    pub const INDEX: u8 = 0x02;
    pub const DATA_REQUEST: u8 = 0x02;
    /// Type I commands
    pub const TRACK_0: u8 = 0x04;
    pub const LOST_DATA: u8 = 0x04;
    pub const CRC_ERROR: u8 = 0x08;
    /// Seek error after type I commands
    pub const NOT_FOUND: u8 = 0x10;
    /// Type I commands
    pub const HEAD_LOADED: u8 = 0x20;
    pub const DELETED_DATA: u8 = 0x20;
    pub const WRITE_PROTECTED: u8 = 0x40;
    pub const NOT_READY: u8 = 0x80;
}

// Flags of the commands
const UPDATE_TRACK: u8 = 0x10;
const LOAD_HEAD: u8 = 0x08;
const VERIFY: u8 = 0x04;
const MULTIPLE: u8 = 0x10;
const DELAY: u8 = 0x04;
const DELETED: u8 = 0x01;
/// The side in the address has to be that of [`SIDE`]
const COMPARE_SIDE: u8 = 0x02;
const SIDE: u8 = 0x08;

/// Registers by address
pub mod register {
    pub const COMMAND: u8 = 0;
    pub const TRACK: u8 = 1;
    pub const SECTOR: u8 = 2;
    pub const DATA: u8 = 3;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    Restore,
    Seek,
    Step,
    ReadSector,
    WriteSector,
    ReadAddress,
    ReadTrack,
    WriteTrack,
}

/// What the chip waits for
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Phase {
    #[default]
    Idle,
    /// The head moves until a time
    Stepping(u64),
    /// The head settles until a time
    Settling(u64),
    /// An address mark
    FindAddress,
    /// The address, of which some bytes have been read
    ReadAddress(u8),
    /// The data mark, for some more bytes
    FindData(u8),
    /// Bytes left of the data and its CRC
    ReadData(u16),
    /// Bytes since the end of the address
    WriteSector(u16),
    WaitForIndex,
    ReadTrack,
    WriteTrack,
}

/// WD2793
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wd2793 {
    command: u8,
    kind: Kind,
    /// Errors, and the type of the data
    flags: u8,
    track: u8,
    sector: u8,
    data: u8,
    is_inwards: bool,

    /// The status register shows the state of the drive, as after type I commands
    shows_drive: bool,
    /// Pins
    interrupt: bool,
    data_request: bool,
    /// Force interrupt: conditions that raise the interrupt
    conditions: u8,
    was_ready: bool,

    phase: Phase,
    /// Bytes that have passed since the start. The disk turns all the time.
    time: u64,
    /// Time when the head is lifted
    head_loaded_until: u64,

    finder: MarkFinder,
    address: [u8; 6],
    /// Index pulses left of a search
    pulses: u8,
    /// The program has written the data register
    has_data: bool,
    /// Byte that is being written
    output: u8,
    /// Second byte of a CRC that is being written
    crc_low: Option<u8>,
}

impl Default for Wd2793 {
    fn default() -> Self {
        Self {
            command: 0,
            kind: Kind::Restore,
            flags: 0,
            track: 0,
            sector: 1,
            data: 0,
            is_inwards: true,
            shows_drive: true,
            interrupt: false,
            data_request: false,
            conditions: 0,
            was_ready: false,
            phase: Phase::Idle,
            time: 0,
            head_loaded_until: 0,
            finder: MarkFinder::default(),
            address: [0; 6],
            pulses: 0,
            has_data: false,
            output: 0,
            crc_low: None,
        }
    }
}

/// Drive that is selected, if any, and its side
pub type Selected<'a> = (Option<&'a mut FloppyDrive>, u8);

fn is_ready(drive: &Option<&mut FloppyDrive>) -> bool {
    drive.as_ref().is_some_and(|drive| drive.has_disk())
}

fn is_turning(drive: &Option<&mut FloppyDrive>) -> bool {
    drive.as_ref().is_some_and(|drive| drive.is_turning())
}

fn is_track_0(drive: &Option<&mut FloppyDrive>) -> bool {
    drive.as_ref().is_some_and(|drive| drive.cylinder() == 0)
}

impl Wd2793 {
    /// INTRQ pin
    pub fn interrupt(&self) -> bool {
        self.interrupt || self.conditions & 0x08 != 0
    }

    /// DRQ pin
    pub fn data_request(&self) -> bool {
        self.data_request
    }

    pub fn is_busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// Registers as they are, without the effects of reading them
    pub fn peek(&self, register: u8, (drive, _): Selected) -> u8 {
        match register & 3 {
            register::COMMAND => self.status(&drive),
            register::TRACK => self.track,
            register::SECTOR => self.sector,
            _ => self.data,
        }
    }

    /// Read a register, after [`Self::run`]
    pub fn read(&mut self, register: u8, selected: Selected) -> u8 {
        let value = self.peek(register, selected);
        match register & 3 {
            register::COMMAND => self.interrupt = false,
            register::DATA => self.data_request = false,
            _ => {}
        }
        value
    }

    /// Write a register, after [`Self::run`]
    pub fn write(&mut self, register: u8, value: u8, (drive, _): Selected) {
        match register & 3 {
            register::COMMAND => self.start(value, drive),
            register::TRACK => self.track = value,
            register::SECTOR => self.sector = value,
            _ => {
                self.data = value;
                self.data_request = false;
                self.has_data = true;
            }
        }
    }

    fn status(&self, drive: &Option<&mut FloppyDrive>) -> u8 {
        let flag = |condition: bool, bit: u8| if condition { bit } else { 0 };
        let common = self.flags
            | flag(self.is_busy(), status::BUSY)
            | flag(!is_ready(drive), status::NOT_READY);
        if !self.shows_drive {
            return common | flag(self.data_request, status::DATA_REQUEST);
        }
        let is_protected = drive.as_ref().is_some_and(|d| d.is_write_protected());
        let has_pulse = is_turning(drive) && self.time % (REVOLUTION as u64) < INDEX_PULSE;
        common
            | flag(has_pulse, status::INDEX)
            | flag(is_track_0(drive), status::TRACK_0)
            | flag(is_protected, status::WRITE_PROTECTED)
            | flag(self.time < self.head_loaded_until, status::HEAD_LOADED)
    }

    // ── Commands ──────────────────────────────────────────────────────────────

    fn start(&mut self, command: u8, mut drive: Option<&mut FloppyDrive>) {
        if let Some(drive) = &mut drive {
            // Of a write command that this one interrupts
            drive.flush();
        }
        let was_busy = self.is_busy();
        self.interrupt = false;
        self.data_request = false;
        self.command = command;
        self.phase = Phase::Idle;
        if command & 0xF0 == 0xD0 {
            self.conditions = command & 0x0F;
            if !was_busy {
                self.shows_drive = true;
                self.flags = 0;
            }
            return;
        }
        // Only another "force interrupt" ends the immediate interrupt
        self.conditions &= 0x08;
        self.flags = 0;
        self.has_data = false;
        self.pulses = SEARCH_PULSES;
        self.shows_drive = command & 0x80 == 0;
        self.kind = match command >> 4 {
            0 => Kind::Restore,
            1 => Kind::Seek,
            2..=7 => Kind::Step,
            8 | 9 => Kind::ReadSector,
            0xA | 0xB => Kind::WriteSector,
            0xC => Kind::ReadAddress,
            0xE => Kind::ReadTrack,
            _ => Kind::WriteTrack,
        };
        if self.shows_drive {
            self.head_loaded_until = if command & LOAD_HEAD != 0 {
                u64::MAX
            } else {
                0
            };
            match command >> 5 {
                2 => self.is_inwards = true,
                3 => self.is_inwards = false,
                _ => {}
            }
            if self.kind == Kind::Restore {
                self.track = 0xFF;
                self.data = 0;
            }
            if self.kind == Kind::Step {
                self.step(drive);
            } else {
                self.seek(drive);
            }
            return;
        }
        if !is_ready(&drive) {
            self.finish(drive);
            return;
        }
        self.head_loaded_until = u64::MAX;
        self.data_request = self.kind == Kind::WriteTrack;
        if command & DELAY != 0 {
            self.phase = Phase::Settling(self.time + SETTLE_TIME);
        } else {
            self.settled(drive);
        }
    }

    /// End of a command
    fn finish(&mut self, drive: Option<&mut FloppyDrive>) {
        if let Some(drive) = drive {
            drive.flush();
        }
        self.phase = Phase::Idle;
        self.interrupt = true;
        if matches!(self.kind, Kind::WriteSector | Kind::WriteTrack) {
            self.data_request = false;
        }
        if self.head_loaded_until > self.time {
            self.head_loaded_until = self.time + HEAD_UNLOAD;
        }
    }

    fn fail(&mut self, flag: u8, drive: Option<&mut FloppyDrive>) {
        self.flags |= flag;
        self.finish(drive);
    }

    /// Move towards the track in the data register
    fn seek(&mut self, drive: Option<&mut FloppyDrive>) {
        if self.track != self.data {
            self.is_inwards = self.data > self.track;
            self.step(drive);
        } else if self.kind == Kind::Restore && !is_track_0(&drive) {
            self.fail(status::NOT_FOUND, drive);
        } else {
            self.finish_moving(drive);
        }
    }

    fn step(&mut self, mut drive: Option<&mut FloppyDrive>) {
        if self.kind != Kind::Step || self.command & UPDATE_TRACK != 0 {
            let change = if self.is_inwards { 1 } else { u8::MAX };
            self.track = self.track.wrapping_add(change);
        }
        if !self.is_inwards && is_track_0(&drive) {
            self.track = 0;
            self.finish_moving(drive);
            return;
        }
        if let Some(drive) = &mut drive {
            drive.step(self.is_inwards);
        }
        let duration = STEP_TIMES[self.command as usize & 3];
        self.phase = Phase::Stepping(self.time + duration);
    }

    fn finish_moving(&mut self, drive: Option<&mut FloppyDrive>) {
        if self.command & VERIFY != 0 {
            self.head_loaded_until = u64::MAX;
            self.phase = Phase::Settling(self.time + SETTLE_TIME);
        } else {
            self.finish(drive);
        }
    }

    /// The head is on the track
    fn settled(&mut self, drive: Option<&mut FloppyDrive>) {
        let is_protected = drive.as_ref().is_some_and(|d| d.is_write_protected());
        if is_protected && matches!(self.kind, Kind::WriteSector | Kind::WriteTrack) {
            self.fail(status::WRITE_PROTECTED, drive);
            return;
        }
        self.phase = match self.kind {
            Kind::ReadTrack | Kind::WriteTrack => Phase::WaitForIndex,
            _ => Phase::FindAddress,
        };
    }

    // ── Time ──────────────────────────────────────────────────────────────────

    /// Let everything happen until a time in ns
    pub fn run(&mut self, now_ns: u64, (mut drive, side): Selected) {
        let end = now_ns / BYTE_NS;
        self.check_conditions(end, &drive);
        while self.time < end {
            match self.phase {
                Phase::Idle => self.time = end,
                Phase::Stepping(until) | Phase::Settling(until) => {
                    self.time = until.clamp(self.time, end);
                    if self.time == until {
                        self.finish_waiting(drive.as_deref_mut());
                    }
                }
                _ if !is_turning(&drive) => self.time = end,
                _ => {
                    self.time += 1;
                    if let Some(drive) = &mut drive {
                        self.next_byte(drive, side);
                    }
                }
            }
        }
    }

    /// Conditions of "force interrupt"
    fn check_conditions(&mut self, end: u64, drive: &Option<&mut FloppyDrive>) {
        let is_ready = is_ready(drive);
        let revolutions = |time: u64| time / REVOLUTION as u64;
        let has_pulse = is_turning(drive) && revolutions(end) > revolutions(self.time);
        let events = [
            is_ready && !self.was_ready,
            !is_ready && self.was_ready,
            has_pulse,
        ];
        for (bit, event) in events.into_iter().enumerate() {
            if event && self.conditions & 1 << bit != 0 {
                self.interrupt = true;
            }
        }
        self.was_ready = is_ready;
    }

    fn finish_waiting(&mut self, drive: Option<&mut FloppyDrive>) {
        match (self.phase, self.kind) {
            (Phase::Settling(_), _) => self.settled(drive),
            (_, Kind::Step) => self.finish_moving(drive),
            _ => self.seek(drive),
        }
    }

    /// A byte passes the head
    fn next_byte(&mut self, drive: &mut FloppyDrive, side: u8) {
        let position = (self.time % REVOLUTION as u64) as usize;
        let Some(cell) = drive.read(side, position) else {
            return;
        };
        let is_writing = matches!(self.phase, Phase::WriteSector(_) | Phase::WriteTrack);
        let kind = if is_writing {
            None
        } else {
            self.finder.next(cell)
        };
        let is_searching = matches!(
            self.phase,
            Phase::FindAddress | Phase::ReadAddress(_) | Phase::FindData(_)
        );
        if position == 0 && is_searching {
            self.pulses -= 1;
            if self.pulses == 0 {
                self.fail(status::NOT_FOUND, Some(drive));
                return;
            }
        }
        match self.phase {
            Phase::FindAddress => {
                if kind == Some(ID_MARK) {
                    self.phase = Phase::ReadAddress(0);
                }
            }
            Phase::ReadAddress(at) => {
                self.address[at as usize] = cell.byte();
                if self.kind == Kind::ReadAddress {
                    self.offer(cell.byte());
                }
                if at < 5 {
                    self.phase = Phase::ReadAddress(at + 1);
                } else {
                    self.use_address(drive);
                }
            }
            Phase::FindData(left) => match kind {
                Some(mark @ (DATA_MARK | DELETED_MARK)) => {
                    if mark == DELETED_MARK {
                        self.flags |= status::DELETED_DATA;
                    }
                    self.phase = Phase::ReadData(self.sector_size() + 2);
                }
                _ if left == 0 => self.phase = Phase::FindAddress,
                _ => self.phase = Phase::FindData(left - 1),
            },
            Phase::ReadData(left) => {
                if left > 2 {
                    self.offer(cell.byte());
                }
                self.phase = Phase::ReadData(left - 1);
                if left == 1 {
                    if self.finder.crc != Crc(0) {
                        self.fail(status::CRC_ERROR, Some(drive));
                    } else {
                        self.finish_sector(drive);
                    }
                }
            }
            Phase::WriteSector(at) => self.write_sector_byte(at, drive, side, position),
            Phase::WaitForIndex if position == 0 => match self.kind {
                Kind::WriteTrack if !self.has_data => {
                    self.fail(status::LOST_DATA, Some(drive));
                }
                Kind::WriteTrack => {
                    self.phase = Phase::WriteTrack;
                    self.crc_low = None;
                    self.write_track_byte(drive, side, position);
                }
                _ => {
                    self.phase = Phase::ReadTrack;
                    self.offer(cell.byte());
                }
            },
            Phase::ReadTrack | Phase::WriteTrack if position == 0 => self.finish(Some(drive)),
            Phase::ReadTrack => self.offer(cell.byte()),
            Phase::WriteTrack => self.write_track_byte(drive, side, position),
            _ => {}
        }
    }

    /// Put a byte into the data register for the program
    fn offer(&mut self, byte: u8) {
        if self.data_request {
            self.flags |= status::LOST_DATA;
        }
        self.data = byte;
        self.data_request = true;
    }

    /// Take the byte that the program has written. A missing one is written as 0.
    fn take(&mut self) -> u8 {
        if std::mem::take(&mut self.has_data) {
            self.data
        } else {
            self.flags |= status::LOST_DATA;
            0
        }
    }

    fn sector_size(&self) -> u16 {
        128 << (self.address[3] & 3)
    }

    /// An address has been read
    fn use_address(&mut self, drive: &mut FloppyDrive) {
        let is_good = self.finder.crc == Crc(0);
        self.flags &= !status::CRC_ERROR;
        if !is_good {
            self.flags |= status::CRC_ERROR;
        }
        let [track, side, sector, ..] = self.address;
        let is_side =
            self.command & COMPARE_SIDE == 0 || side & 1 == u8::from(self.command & SIDE != 0);
        let is_sector = is_side && sector == self.sector;
        self.phase = Phase::FindAddress;
        match self.kind {
            Kind::ReadAddress => {
                self.sector = track;
                self.finish(Some(drive));
            }
            _ if !is_good || track != self.track => {}
            Kind::ReadSector if is_sector => {
                self.phase = Phase::FindData(DATA_MARK_WINDOW);
            }
            Kind::WriteSector if is_sector => {
                self.phase = Phase::WriteSector(1);
            }
            Kind::ReadSector | Kind::WriteSector => {}
            // Verification
            _ => self.finish(Some(drive)),
        }
    }

    fn finish_sector(&mut self, drive: &mut FloppyDrive) {
        if self.command & MULTIPLE != 0 {
            drive.flush();
            self.sector = self.sector.wrapping_add(1);
            self.pulses = SEARCH_PULSES;
            self.phase = Phase::FindAddress;
        } else {
            self.finish(Some(drive));
        }
    }

    fn write_sector_byte(&mut self, at: u16, drive: &mut FloppyDrive, side: u8, position: usize) {
        let data_end = WRITE_KIND + self.sector_size();
        let mut cell = None;
        match at {
            FIRST_REQUEST => {
                self.has_data = false;
                self.data_request = true;
            }
            FIRST_DEADLINE if !self.has_data => {
                self.fail(status::LOST_DATA, Some(drive));
                return;
            }
            WRITE_ZEROS..WRITE_MARKS => cell = Some(Cell::Data(0)),
            WRITE_MARKS..WRITE_KIND => cell = Some(Cell::Mark),
            WRITE_KIND => {
                let is_deleted = self.command & DELETED != 0;
                let mark = if is_deleted { DELETED_MARK } else { DATA_MARK };
                cell = Some(Cell::Data(mark));
                self.output = self.take();
                self.data_request = true;
            }
            _ if at > WRITE_KIND && at <= data_end => {
                cell = Some(Cell::Data(self.output));
                if at < data_end {
                    self.output = self.take();
                    self.data_request = at + 1 < data_end;
                }
            }
            _ if at > data_end => {
                let [high, low] = self.finder.crc.0.to_be_bytes();
                cell = match at - data_end {
                    1 => {
                        self.crc_low = Some(low);
                        Some(Cell::Data(high))
                    }
                    2 => self.crc_low.take().map(Cell::Data),
                    _ => Some(Cell::Data(0xFE)),
                };
                if at == data_end + 3 {
                    drive.write(side, position, Cell::Data(0xFE));
                    self.finish_sector(drive);
                    return;
                }
            }
            _ => {}
        }
        if let Some(cell) = cell {
            self.put(cell, drive, side, position);
        }
        self.phase = Phase::WriteSector(at + 1);
    }

    /// Write a byte. The CRC is that of what is written, not of what was there.
    fn put(&mut self, cell: Cell, drive: &mut FloppyDrive, side: u8, position: usize) {
        drive.write(side, position, cell);
        self.finder.next(cell);
    }

    /// Bytes with a meaning in a track to write: F5 a mark, F6 a mark of the index, F7
    /// the CRC in two bytes
    fn write_track_byte(&mut self, drive: &mut FloppyDrive, side: u8, position: usize) {
        self.data_request = true;
        let cell = if let Some(low) = self.crc_low.take() {
            Cell::Data(low)
        } else {
            match self.take() {
                0xF5 => Cell::Mark,
                0xF6 => Cell::Data(0xC2),
                0xF7 => {
                    let [high, low] = self.finder.crc.0.to_be_bytes();
                    self.crc_low = Some(low);
                    self.data_request = false;
                    Cell::Data(high)
                }
                byte => Cell::Data(byte),
            }
        };
        self.put(cell, drive, side, position);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floppy::FloppyGeometry;

    struct Setup {
        chip: Wd2793,
        drive: FloppyDrive,
        now: u64,
    }

    impl Setup {
        /// A disk whose sectors are filled with their number
        fn new() -> Self {
            let geometry = FloppyGeometry {
                cylinders: 80,
                heads: 2,
                sectors: 9,
            };
            let image = (0..1440).flat_map(|n| [n as u8; 512]).collect();
            let mut drive = FloppyDrive::default();
            drive.insert(image, geometry).unwrap();
            drive.set_motor(true);
            Self {
                chip: Wd2793::default(),
                drive,
                now: 0,
            }
        }

        fn wait(&mut self, micros: u64) {
            self.now += micros * 1000;
            self.chip.run(self.now, (Some(&mut self.drive), 0));
        }

        fn write(&mut self, register: u8, value: u8) {
            let selected = (Some(&mut self.drive), 0);
            self.chip.write(register, value, selected);
        }

        fn status(&mut self) -> u8 {
            let selected = (Some(&mut self.drive), 0);
            self.chip.read(register::COMMAND, selected)
        }

        /// Run a command. Bytes to write are taken from `output`. Returns the bytes
        /// that were read, the status, and the duration in ms.
        fn command(&mut self, command: u8, output: &mut dyn Iterator<Item = u8>) -> Done {
            let start = self.now;
            let mut input = Vec::new();
            self.write(register::COMMAND, command);
            let writes = matches!(command >> 4, 0xA | 0xB | 0xF);
            while !self.chip.interrupt() {
                if self.chip.data_request() {
                    if writes {
                        if let Some(byte) = output.next() {
                            self.write(register::DATA, byte);
                        }
                    } else {
                        let selected = (Some(&mut self.drive), 0);
                        input.push(self.chip.read(register::DATA, selected));
                    }
                }
                self.wait(10);
                assert!(self.now - start < 20_000_000_000, "{:?}", self.chip);
            }
            if self.chip.data_request() {
                let selected = (Some(&mut self.drive), 0);
                input.push(self.chip.read(register::DATA, selected));
            }
            let status = self.status();
            assert!(!self.chip.interrupt());
            Done {
                input,
                status,
                ms: (self.now - start) / 1_000_000,
            }
        }

        fn read(&mut self, command: u8) -> Done {
            self.command(command, &mut std::iter::empty())
        }

        fn seek(&mut self, track: u8) -> Done {
            self.write(register::DATA, track);
            self.read(0x14)
        }
    }

    struct Done {
        input: Vec<u8>,
        status: u8,
        ms: u64,
    }

    #[test]
    fn moving_the_head() {
        let mut setup = Setup::new();
        let done = setup.seek(10);
        assert_eq!(done.status & !status::INDEX, status::HEAD_LOADED);
        // Steps of 6 ms, 30 ms to settle, and up to a sector to verify
        assert!((90..115).contains(&done.ms), "{}", done.ms);
        assert_eq!(setup.drive.cylinder(), 10);
        // Step out twice, the second time without the track register
        setup.read(0x70);
        setup.read(0x60);
        assert_eq!((setup.drive.cylinder(), setup.chip.track), (8, 9));
        let done = setup.read(0x24);
        assert_eq!(done.status & status::NOT_FOUND, status::NOT_FOUND);
        assert!((830..1040).contains(&done.ms), "{}", done.ms);
        let done = setup.read(0x03);
        assert_eq!(done.status & !status::INDEX, status::TRACK_0);
        assert_eq!((setup.drive.cylinder(), setup.chip.track), (0, 0));
        assert!((200..250).contains(&done.ms), "{}", done.ms);
    }

    #[test]
    fn reading_sectors() {
        let mut setup = Setup::new();
        setup.seek(2);
        setup.write(register::SECTOR, 3);
        let done = setup.read(0x80);
        assert_eq!((done.input, done.status), (vec![38; 512], 0));
        assert!(done.ms < 220);
        let done = setup.read(0x90);
        assert_eq!(done.status, status::NOT_FOUND);
        assert_eq!(done.input.len(), 7 * 512);
        assert_eq!(done.input.last(), Some(&44));
        assert_eq!(setup.chip.sector, 10);
        // On the other side
        setup.write(register::SECTOR, 3);
        let done = setup.read(0x8A);
        assert_eq!(done.status, status::NOT_FOUND);
    }

    #[test]
    fn writing_sectors() {
        let mut setup = Setup::new();
        setup.seek(1);
        let mut bytes = (0..=255).cycle().take(1024);
        setup.write(register::SECTOR, 8);
        let done = setup.command(0xB0, &mut bytes);
        assert_eq!(done.status, status::NOT_FOUND, "there is no sector 10");
        let image = setup.drive.image().unwrap();
        let start = (18 + 7) * 512;
        let expected: Vec<u8> = (0..=255).cycle().take(1024).collect();
        assert_eq!(image[start..start + 1024], expected);
        assert_eq!((image[start - 1], image[start + 1024]), (24, 27));

        // The program does not answer: nothing is written
        setup.write(register::SECTOR, 7);
        let done = setup.command(0xA0, &mut std::iter::empty());
        assert_eq!(done.status, status::LOST_DATA);
        // It stops: the rest is 0
        let done = setup.command(0xA1, &mut [1u8; 100].into_iter());
        assert_eq!(done.status, status::LOST_DATA);
        let sector = &setup.drive.image().unwrap()[start - 512..start];
        assert_eq!(sector[98..102], [1, 1, 0, 0]);
        let done = setup.read(0x80);
        assert_eq!((done.input.len(), done.status), (512, status::DELETED_DATA));

        setup.drive.set_write_protected(true);
        let done = setup.command(0xA0, &mut [1u8; 512].into_iter());
        assert_eq!(done.status, status::WRITE_PROTECTED);
    }

    /// What a program writes to format a track
    fn track_data(cylinder: u8, fill: u8) -> Vec<u8> {
        let mut bytes = vec![0x4E; 80];
        for sector in 1..=9 {
            bytes.extend([0; 12]);
            bytes.extend([0xF5, 0xF5, 0xF5, 0xFE, cylinder, 0, sector, 2, 0xF7]);
            bytes.extend([0x4E; 22]);
            bytes.extend([0; 12]);
            bytes.extend([0xF5, 0xF5, 0xF5, 0xFB]);
            bytes.extend([fill; 512]);
            bytes.push(0xF7);
            bytes.extend([0x4E; 80]);
        }
        bytes
    }

    #[test]
    fn formatting_and_reading_a_track() {
        let mut setup = Setup::new();
        setup.seek(3);
        let mut bytes = track_data(3, 0xE5).into_iter().chain([0x4E].repeat(1000));
        let done = setup.command(0xF0, &mut bytes);
        assert_eq!(done.status, 0);
        assert!((200..400).contains(&done.ms), "{}", done.ms);
        let image = setup.drive.image().unwrap();
        assert_eq!(image[54 * 512..63 * 512], [0xE5; 9 * 512]);
        assert_eq!((image[54 * 512 - 1], image[63 * 512]), (53, 63));

        let done = setup.read(0xE0);
        assert_eq!(done.input.len(), REVOLUTION);
        assert_eq!(done.input[92..100], [0xA1, 0xA1, 0xA1, 0xFE, 3, 0, 1, 2]);
        let done = setup.read(0xC0);
        assert_eq!(done.status, 0);
        assert_eq!(done.input.len(), 6);
        assert_eq!((done.input[0], done.input[3]), (3, 2));
        assert_eq!(setup.chip.sector, 3);
    }

    #[test]
    fn interrupting_commands() {
        let mut setup = Setup::new();
        setup.write(register::COMMAND, 0x80);
        setup.wait(1000);
        assert_eq!(setup.status() & status::BUSY, status::BUSY);
        setup.write(register::COMMAND, 0xD0);
        assert!(!setup.chip.interrupt() && !setup.chip.is_busy());
        setup.write(register::COMMAND, 0xD8);
        setup.status();
        assert!(setup.chip.interrupt(), "reading does not end it");
        setup.write(register::COMMAND, 0xD4);
        assert!(!setup.chip.interrupt());
        let mut pulses = 0;
        for _ in 0..1000 {
            setup.wait(1000);
            pulses += u32::from(setup.chip.interrupt());
            setup.status();
        }
        assert_eq!(pulses, 5);
        setup.write(register::COMMAND, 0xD2);
        setup.drive.eject();
        setup.wait(1);
        assert!(setup.chip.interrupt());
        assert_eq!(setup.status() & status::NOT_READY, status::NOT_READY);
        assert_eq!(setup.read(0x80).ms, 0);
    }

    #[test]
    fn a_search_waits_for_the_motor() {
        let mut setup = Setup::new();
        setup.drive.set_motor(false);
        setup.write(register::COMMAND, 0x80);
        setup.wait(5_000_000);
        assert!(setup.chip.is_busy());
        setup.write(register::TRACK, 5);
        setup.drive.set_motor(true);
        setup.wait(1_100_000);
        assert_eq!(setup.status(), status::NOT_FOUND);
    }
}

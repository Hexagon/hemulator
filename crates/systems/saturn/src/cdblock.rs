//! CD block: the drive with its sector buffer and command interface
//!
//! The SH-1 program of the CD block is not emulated, but what its commands do.
//! Commands are written to four registers, which then hold the answer.
//! Sectors go through filters into buffer partitions, from where the program
//! takes the data.

use emu_core::optical::msf::LBA_OFFSET;
use emu_core::optical::sector::RawSector;
use emu_core::optical::{Disc, Msf};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Bits of the interrupt register HIRQ
mod hirq {
    pub const COMMAND_OK: u16 = 0x0001;
    pub const DATA_READY: u16 = 0x0002;
    pub const SECTOR_STORED: u16 = 0x0004;
    pub const BUFFER_FULL: u16 = 0x0008;
    pub const PLAY_END: u16 = 0x0010;
    pub const DISC_CHANGED: u16 = 0x0020;
    pub const SELECTOR_DONE: u16 = 0x0040;
    pub const HOST_TRANSFER_END: u16 = 0x0080;
    pub const COPY_DONE: u16 = 0x0100;
    pub const FILE_DONE: u16 = 0x0200;
    pub const SUBCODE_Q: u16 = 0x0400;
}

/// State of the drive, in the status byte
mod status {
    pub const PAUSE: u8 = 0x01;
    pub const PLAY: u8 = 0x03;
    pub const SEEK: u8 = 0x04;
    pub const SCAN: u8 = 0x05;
    pub const NO_DISC: u8 = 0x07;
    /// Report without a command
    pub const PERIODIC: u8 = 0x20;
    pub const REJECT: u8 = 0xFF;
}

/// Numbers of selectors (filter and partition) and of sectors in the buffer
const SELECTORS: usize = 24;
const BUFFER_SECTORS: usize = 200;
/// Sectors that are played between two jumps while scanning, and the length of
/// a jump
const SCAN_PLAYED: u8 = 3;
const SCAN_JUMP: u32 = 100;
/// No connection to a filter
const NOT_CONNECTED: u8 = 0xFF;
/// Clock cycles for a command
const COMMAND_TIME: u32 = 3000;
/// Sectors per second at normal speed
const SECTOR_RATE: u32 = 75;
/// Files that the CD block remembers from a directory
const MAX_FILES: usize = 254;
const NO_CHANGE: u32 = 0xFF_FFFF;

#[derive(Clone, Serialize, Deserialize)]
struct Sector {
    #[serde(with = "emu_core::serde_state::blob")]
    raw: Vec<u8>,
    fad: u32,
}

impl Sector {
    fn is_mode_2(&self) -> bool {
        self.raw[15] == 2
    }

    /// File and channel number, submode and coding information
    fn subheader(&self) -> [u8; 4] {
        if self.is_mode_2() {
            [self.raw[16], self.raw[17], self.raw[18], self.raw[19]]
        } else {
            [0; 4]
        }
    }

    /// The part for a sector length setting
    fn data(&self, length: u8) -> &[u8] {
        match length {
            0 if self.is_mode_2() && self.raw[18] & 0x20 != 0 => &self.raw[24..24 + 2324],
            0 if self.is_mode_2() => &self.raw[24..24 + 2048],
            0 => &self.raw[16..16 + 2048],
            1 => &self.raw[16..],
            2 => &self.raw[12..],
            _ => &self.raw,
        }
    }

    /// Where data from the program goes
    fn put_offset(&self, length: u8) -> usize {
        [16, 16, 12, 0][length as usize & 3]
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Filter {
    fad: u32,
    range: u32,
    mode: u8,
    channel: u8,
    file: u8,
    submode_mask: u8,
    submode: u8,
    coding_mask: u8,
    coding: u8,
    /// Partition for matching sectors, and the filter for the others
    matching: u8,
    other: u8,
}

impl Filter {
    fn new(number: usize) -> Self {
        Self {
            fad: 0,
            range: 0,
            mode: 0,
            channel: 0,
            file: 0,
            submode_mask: 0,
            submode: 0,
            coding_mask: 0,
            coding: 0,
            matching: number as u8,
            other: NOT_CONNECTED,
        }
    }

    fn reset_conditions(&mut self) {
        *self = Self {
            matching: self.matching,
            other: self.other,
            ..Self::new(0)
        };
    }

    fn matches(&self, sector: &Sector) -> bool {
        let mode = self.mode;
        let mut result = true;
        if sector.is_mode_2() {
            let [file, channel, submode, coding] = sector.subheader();
            result = (mode & 1 == 0 || file == self.file)
                && (mode & 2 == 0 || channel == self.channel)
                && (mode & 4 == 0 || submode & self.submode_mask == self.submode)
                && (mode & 8 == 0 || coding & self.coding_mask == self.coding);
            if mode & 0x10 != 0 {
                result = !result;
            }
        }
        let range = self.fad..self.fad + self.range;
        result && (mode & 0x40 == 0 || range.contains(&sector.fad))
    }
}

/// A file or directory
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct FileEntry {
    fad: u32,
    size: u32,
    unit: u8,
    gap: u8,
    number: u8,
    attributes: u8,
}

/// Data that the program reads or writes through the data port
#[derive(Clone, Serialize, Deserialize)]
enum Transfer {
    None,
    /// Table of contents, file information or subcode
    Info(VecDeque<u16>),
    /// Sectors of a partition
    Sectors {
        partition: usize,
        first: usize,
        count: usize,
        /// Position in the data: sector and byte
        sector: usize,
        offset: usize,
        /// Free the sectors at the end
        delete: bool,
        /// The program writes them
        put: bool,
    },
}

#[derive(Serialize, Deserialize)]
pub struct CdBlock {
    #[serde(skip)]
    disc: Option<Disc>,
    command: [u16; 4],
    reply: [u16; 4],
    hirq: u16,
    hirq_mask: u16,
    /// Clock cycles until the command is executed
    command_time: u32,
    /// The answer has not been read yet, so there are no periodic reports.
    command_active: bool,

    status: u8,
    fad: u32,
    options: u8,
    repeat: u8,
    max_repeat: u8,
    play_start: u32,
    play_end: u32,
    playing_file: bool,
    scan_backward: bool,
    /// Sectors played since the last jump
    scan_count: u8,
    /// Time to the next sector or report, in units of clock cycles * 75
    sector_time: i64,
    single_speed: bool,

    filters: [Filter; SELECTORS],
    partitions: Vec<Vec<Sector>>,
    /// Filter that gets the sectors from the drive
    connection: u8,
    last_partition: u8,
    get_length: u8,
    put_length: u8,
    calculated_size: u32,
    /// Result of a search for a sector: its place in the partition, the
    /// partition, and its address
    found: (u16, u8, u32),

    transfer: Transfer,
    transferred_words: u32,

    directory: Vec<FileEntry>,
    /// Number of the first file in the list after "." and ".."
    first_file: u32,
    /// Position and length of the current directory
    current_directory: (u32, u32),

    authenticated: bool,
    /// Sound from audio tracks for the SCSP
    audio: VecDeque<[i16; 2]>,
}

impl CdBlock {
    pub fn new() -> Self {
        Self {
            disc: None,
            command: [0; 4],
            reply: [0x0043, 0x4442, 0x4C4F, 0x434B],
            hirq: 0x7FF,
            hirq_mask: 0,
            command_time: 0,
            command_active: false,
            status: status::NO_DISC,
            fad: LBA_OFFSET,
            options: 0,
            repeat: 0,
            max_repeat: 0,
            play_start: LBA_OFFSET,
            play_end: 0,
            playing_file: false,
            scan_backward: false,
            scan_count: 0,
            sector_time: 0,
            single_speed: false,
            filters: std::array::from_fn(Filter::new),
            partitions: vec![Vec::new(); SELECTORS],
            connection: NOT_CONNECTED,
            last_partition: NOT_CONNECTED,
            get_length: 0,
            put_length: 0,
            calculated_size: 0,
            found: (0, 0, 0),
            transfer: Transfer::None,
            transferred_words: 0,
            directory: Vec::new(),
            first_file: 2,
            current_directory: (0, 0),
            authenticated: false,
            audio: VecDeque::new(),
        }
    }

    pub fn reset(&mut self) {
        let disc = self.disc.take();
        *self = Self::new();
        self.set_disc(disc);
    }

    pub fn disc(&self) -> Option<&Disc> {
        self.disc.as_ref()
    }

    /// Change the disc.
    pub fn set_disc(&mut self, disc: Option<Disc>) {
        self.status = if disc.is_some() {
            status::PAUSE
        } else {
            status::NO_DISC
        };
        self.disc = disc;
        self.fad = LBA_OFFSET;
        self.authenticated = false;
        self.directory.clear();
        self.current_directory = (0, 0);
        self.hirq |= hirq::DISC_CHANGED;
    }

    /// State after the BIOS has started the program of the disc
    pub fn prepare_for_program(&mut self) {
        self.authenticated = true;
        self.hirq = 0xFC1;
        self.reply = self.report(self.status);
    }

    /// Take the disc from another state of the machine, after loading a save
    /// state.
    pub fn keep_disc(&mut self, other: &mut Self) {
        self.disc = other.disc.take();
        if self.disc.is_none() {
            self.status = status::NO_DISC;
        }
    }

    // --- Registers ---

    /// Interrupt line to the SCU
    pub fn interrupt(&self) -> bool {
        self.hirq & self.hirq_mask != 0
    }

    pub fn read_register(&mut self, offset: u32) -> u16 {
        match offset & 0x3C {
            0x08 => self.hirq,
            0x0C => self.hirq_mask,
            0x18 => self.reply[0],
            0x1C => self.reply[1],
            0x20 => self.reply[2],
            0x24 => {
                self.command_active = false;
                self.reply[3]
            }
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u32, val: u16) {
        match offset & 0x3C {
            // Zeros clear
            0x08 => self.hirq &= val,
            0x0C => self.hirq_mask = val,
            0x18 => {
                self.command_active = true;
                self.command[0] = val;
            }
            0x1C => self.command[1] = val,
            0x20 => self.command[2] = val,
            0x24 => {
                self.command[3] = val;
                self.command_active = true;
                self.command_time = COMMAND_TIME;
            }
            _ => {}
        }
    }

    /// Read a word from the data port.
    pub fn read_data(&mut self) -> u16 {
        let val = match &mut self.transfer {
            Transfer::Info(words) => words.pop_front(),
            Transfer::Sectors {
                partition,
                first,
                count,
                sector,
                offset,
                put: false,
                ..
            } if *sector < *count => {
                let source = self.partitions[*partition].get(*first + *sector);
                source.map(|source| {
                    let data = source.data(self.get_length);
                    let val = u16::from_be_bytes([data[*offset], data[*offset + 1]]);
                    *offset += 2;
                    if *offset >= data.len() {
                        *offset = 0;
                        *sector += 1;
                    }
                    val
                })
            }
            _ => None,
        };
        if val.is_some() {
            self.transferred_words += 1;
        }
        val.unwrap_or(0xFFFF)
    }

    /// Write a word to the data port.
    pub fn write_data(&mut self, val: u16) {
        if let Transfer::Sectors {
            partition,
            first,
            count,
            sector,
            offset,
            put: true,
            ..
        } = &mut self.transfer
        {
            if sector < count {
                if let Some(target) = self.partitions[*partition].get_mut(*first + *sector) {
                    let start = target.put_offset(self.put_length) + *offset;
                    target.raw[start..start + 2].copy_from_slice(&val.to_be_bytes());
                }
                *offset += 2;
                if *offset >= [2048, 2336, 2340, 2352][self.put_length as usize & 3] {
                    *offset = 0;
                    *sector += 1;
                }
                self.transferred_words += 1;
            }
        }
    }

    /// The next stereo sample of an audio track
    pub fn next_audio(&mut self) -> [i16; 2] {
        self.audio.pop_front().unwrap_or([0; 2])
    }

    // --- Drive ---

    fn free_sectors(&self) -> usize {
        let used: usize = self.partitions.iter().map(Vec::len).sum();
        BUFFER_SECTORS.saturating_sub(used)
    }

    /// Let time pass.
    pub fn advance(&mut self, cycles: u32, clock_hz: u32) {
        if self.command_time > 0 {
            self.command_time = self.command_time.saturating_sub(cycles);
            if self.command_time == 0 {
                self.execute();
            }
        }
        self.sector_time -= cycles as i64 * SECTOR_RATE as i64;
        if self.sector_time > 0 {
            return;
        }
        let double_speed = self.status == status::PLAY && !self.single_speed && !self.at_audio();
        self.sector_time += clock_hz as i64 >> double_speed as u32;
        match self.status {
            status::SEEK => self.status = status::PLAY,
            status::PLAY => self.play_sector(),
            status::SCAN => self.scan_sector(),
            _ => {}
        }
        if !self.command_active {
            let status = self.reported_status() | status::PERIODIC;
            self.reply = self.report(status);
            self.hirq |= hirq::SUBCODE_Q;
        }
    }

    fn track(&self) -> u8 {
        let lba = self.fad.saturating_sub(LBA_OFFSET);
        self.disc
            .as_ref()
            .and_then(|disc| disc.track_at(lba))
            .map_or(1, |track| track.number)
    }

    fn at_audio(&self) -> bool {
        let lba = self.fad.saturating_sub(LBA_OFFSET);
        self.disc
            .as_ref()
            .and_then(|disc| disc.track_at(lba))
            .is_some_and(|track| !track.kind.is_data())
    }

    fn read_sector(&self, fad: u32) -> Option<RawSector> {
        let disc = self.disc.as_ref()?;
        disc.read_sector(fad.checked_sub(LBA_OFFSET)?).ok()
    }

    /// Read the next sector while playing.
    fn play_sector(&mut self) {
        if self.fad >= self.play_end {
            self.end_of_play();
            return;
        }
        let audio = self.at_audio();
        if !audio && self.free_sectors() == 0 {
            // Waits until the program frees some
            self.hirq |= hirq::BUFFER_FULL;
            return;
        }
        if let Some(sector) = self.read_sector(self.fad) {
            if audio {
                // A second of sound at most, in case nobody listens
                if self.audio.len() < 44_100 {
                    let samples = sector.0.as_chunks::<4>().0.iter();
                    self.audio.extend(samples.map(|bytes| {
                        [
                            i16::from_le_bytes([bytes[0], bytes[1]]),
                            i16::from_le_bytes([bytes[2], bytes[3]]),
                        ]
                    }));
                }
            } else {
                let sector = Sector {
                    raw: sector.0.to_vec(),
                    fad: self.fad,
                };
                if self.store(sector, self.connection) {
                    self.hirq |= hirq::SECTOR_STORED;
                    if self.free_sectors() == 0 {
                        self.hirq |= hirq::BUFFER_FULL;
                    }
                }
            }
        }
        self.fad += 1;
        if self.fad >= self.play_end {
            self.end_of_play();
        }
    }

    /// Play a few sectors, then jump.
    fn scan_sector(&mut self) {
        self.play_sector();
        self.scan_count += 1;
        if self.status != status::SCAN || self.scan_count < SCAN_PLAYED {
            return;
        }
        self.scan_count = 0;
        self.fad = if self.scan_backward {
            let back = self.fad.saturating_sub(SCAN_JUMP + SCAN_PLAYED as u32);
            back.max(LBA_OFFSET)
        } else {
            self.fad + SCAN_JUMP
        };
    }

    fn end_of_play(&mut self) {
        // 15 repeats without an end
        if self.repeat < self.max_repeat || self.max_repeat == 15 {
            self.repeat = (self.repeat + 1).min(14);
            self.fad = self.play_start;
            return;
        }
        self.status = status::PAUSE;
        self.options = 0;
        self.hirq |= hirq::PLAY_END;
        if std::mem::take(&mut self.playing_file) {
            self.hirq |= hirq::FILE_DONE;
        }
    }

    /// Put a sector through the filters. Returns whether a partition took it.
    fn store(&mut self, sector: Sector, mut filter: u8) -> bool {
        for _ in 0..SELECTORS {
            let Some(current) = self.filters.get(filter as usize) else {
                return false;
            };
            if current.matches(&sector) {
                self.last_partition = current.matching;
                let Some(partition) = self.partitions.get_mut(current.matching as usize) else {
                    return false;
                };
                partition.push(sector);
                return true;
            }
            filter = current.other;
        }
        false
    }

    // --- Commands ---

    fn reported_status(&self) -> u8 {
        // The drive pauses while the buffer is full.
        if self.status == status::PLAY && !self.at_audio() && self.free_sectors() == 0 {
            status::PAUSE
        } else {
            self.status
        }
    }

    /// The answer of most commands: state and position of the drive
    fn report(&self, status: u8) -> [u16; 4] {
        if self.disc.is_none() {
            return [(status as u16) << 8 | 0xFF, 0xFFFF, 0xFFFF, 0xFFFF];
        }
        let control = if self.at_audio() { 0x01 } else { 0x41 };
        [
            (status as u16) << 8 | (self.options as u16) << 4 | self.repeat as u16,
            control << 8 | self.track() as u16,
            0x100 | (self.fad >> 16) as u16,
            self.fad as u16,
        ]
    }

    fn short_reply(&self, low: u8, rest: [u16; 3]) -> [u16; 4] {
        let first = (self.reported_status() as u16) << 8 | low as u16;
        [first, rest[0], rest[1], rest[2]]
    }

    fn execute(&mut self) {
        let [c1, c2, c3, c4] = self.command;
        let low = c1 as u8;
        let selector = (c3 >> 8) as usize;
        let mut events = hirq::COMMAND_OK;
        // Commands with a selector need a valid one
        let valid = selector < SELECTORS;
        let reply = match c1 >> 8 {
            0x01 => {
                self.hirq &= !hirq::DISC_CHANGED;
                // Version, no MPEG card, drive
                Some(self.short_reply(0, [0x0001, 0, 0x0400]))
            }
            0x02 => {
                let toc = self.table_of_contents();
                let words = toc.iter().flat_map(|&val| [(val >> 16) as u16, val as u16]);
                self.start_transfer(Transfer::Info(words.collect()));
                events |= hirq::DATA_READY;
                Some(self.short_reply(0, [0xCC, 0, 0]))
            }
            0x03 => {
                let leadout = self.leadout();
                Some(match low {
                    // One session: its number, and the end
                    0 => self.short_reply(0, [0, 0x100 | (leadout >> 16) as u16, leadout as u16]),
                    1 => self.short_reply(0, [0, 0x100, 0]),
                    _ => self.short_reply(0, [0, 0xFFFF, 0xFFFF]),
                })
            }
            0x04 => {
                if self.disc.is_some() {
                    self.status = status::PAUSE;
                    self.fad = LBA_OFFSET;
                }
                self.single_speed = low & 0x10 != 0;
                if low & 1 != 0 {
                    self.reset_selectors(0xFC);
                    self.connection = NOT_CONNECTED;
                    self.end_transfer();
                }
                self.hirq &= 0xFFE5;
                events |= hirq::SELECTOR_DONE;
                None
            }
            0x06 => {
                let words = std::mem::take(&mut self.transferred_words);
                let active = !matches!(self.transfer, Transfer::None);
                if active {
                    events |= hirq::HOST_TRANSFER_END;
                }
                self.end_transfer();
                Some(if active || words != 0 {
                    self.short_reply((words >> 16) as u8, [words as u16, 0, 0])
                } else {
                    self.short_reply(0xFF, [0xFFFF, 0, 0])
                })
            }
            0x10 => {
                let start = (c1 as u32 & 0xFF) << 16 | c2 as u32;
                let end = (c3 as u32 & 0xFF) << 16 | c4 as u32;
                self.play(start, end, (c3 >> 8) as u8);
                None
            }
            0x11 => {
                self.seek((c1 as u32 & 0xFF) << 16 | c2 as u32);
                None
            }
            0x12 if low > 1 => self.reject(),
            0x12 => {
                if self.disc.is_some() {
                    self.status = status::SCAN;
                    self.scan_backward = low == 1;
                    self.scan_count = 0;
                    if self.play_end == 0 {
                        self.play_end = self.leadout();
                    }
                }
                None
            }
            0x20 => {
                let words = if low == 0 {
                    self.subcode_q()
                } else {
                    // Discs have no R to W data here
                    vec![0; 12]
                };
                let count = words.len() as u16;
                self.start_transfer(Transfer::Info(words.into()));
                events |= hirq::DATA_READY;
                Some(self.short_reply(0, [count, 0, 0]))
            }
            0x30 => {
                self.connection = selector as u8;
                events |= hirq::SELECTOR_DONE;
                None
            }
            0x31 => Some(self.short_reply(0, [0, (self.connection as u16) << 8, 0])),
            0x32 => Some(self.short_reply(0, [0, (self.last_partition as u16) << 8, 0])),
            0x40..=0x47 if !valid => self.reject(),
            0x40 => {
                let filter = &mut self.filters[selector];
                filter.fad = (c1 as u32 & 0xFF) << 16 | c2 as u32;
                filter.range = (c3 as u32 & 0xFF) << 16 | c4 as u32;
                events |= hirq::SELECTOR_DONE;
                None
            }
            0x41 => {
                let Filter { fad, range, .. } = self.filters[selector];
                let rest = [fad as u16, (range >> 16) as u16, range as u16];
                Some(self.short_reply((fad >> 16) as u8, rest))
            }
            0x42 => {
                let filter = &mut self.filters[selector];
                filter.channel = low;
                [filter.submode_mask, filter.coding_mask] = c2.to_be_bytes();
                filter.file = c3 as u8;
                [filter.submode, filter.coding] = c4.to_be_bytes();
                events |= hirq::SELECTOR_DONE;
                None
            }
            0x43 => {
                let filter = &self.filters[selector];
                let rest = [
                    u16::from_be_bytes([filter.submode_mask, filter.coding_mask]),
                    filter.file as u16,
                    u16::from_be_bytes([filter.submode, filter.coding]),
                ];
                Some(self.short_reply(filter.channel, rest))
            }
            0x44 => {
                let filter = &mut self.filters[selector];
                if low & 0x80 != 0 {
                    filter.reset_conditions();
                } else {
                    filter.mode = low;
                }
                events |= hirq::SELECTOR_DONE;
                None
            }
            0x45 => Some(self.short_reply(self.filters[selector].mode, [0; 3])),
            0x46 => {
                let filter = &mut self.filters[selector];
                let [matching, other] = c2.to_be_bytes();
                if low & 1 != 0 {
                    filter.matching = matching;
                }
                if low & 2 != 0 {
                    filter.other = other;
                }
                events |= hirq::SELECTOR_DONE;
                None
            }
            0x47 => {
                let filter = &self.filters[selector];
                let connections = u16::from_be_bytes([filter.matching, filter.other]);
                Some(self.short_reply(0, [connections, 0, 0]))
            }
            0x48 => {
                if low == 0 {
                    if valid {
                        self.partitions[selector].clear();
                    }
                } else {
                    self.reset_selectors(low);
                }
                events |= hirq::SELECTOR_DONE;
                None
            }
            0x50 => {
                let rest = [
                    self.free_sectors() as u16,
                    (SELECTORS as u16) << 8,
                    BUFFER_SECTORS as u16,
                ];
                Some(self.short_reply(0, rest))
            }
            0x51 => {
                let count = self.partitions.get(selector).map_or(0, Vec::len);
                Some(self.short_reply(0, [0, 0, count as u16]))
            }
            0x52 => match self.range(selector, c2, c4) {
                Some(range) => {
                    let sectors = self.partitions[selector][range].iter();
                    let bytes: usize = sectors.map(|s| s.data(self.get_length).len()).sum();
                    self.calculated_size = bytes as u32 / 2;
                    events |= hirq::SELECTOR_DONE;
                    None
                }
                None => self.reject(),
            },
            0x53 => {
                let size = self.calculated_size;
                Some(self.short_reply((size >> 16) as u8, [size as u16, 0, 0]))
            }
            0x54 => match self.range(selector, c2, 1) {
                Some(range) => {
                    let sector = &self.partitions[selector][range.start];
                    let [file, channel, submode, coding] = sector.subheader();
                    let rest = [
                        sector.fad as u16,
                        u16::from_be_bytes([file, channel]),
                        u16::from_be_bytes([submode, coding]),
                    ];
                    Some(self.short_reply((sector.fad >> 16) as u8, rest))
                }
                None => self.reject(),
            },
            // Search for the last sector up to an address
            0x55 => match self.range(selector, c2, 0xFFFF) {
                Some(range) => {
                    let limit = (c3 as u32 & 0xFF) << 16 | c4 as u32;
                    let sectors = &self.partitions[selector];
                    let best = range
                        .filter(|&i| sectors[i].fad <= limit)
                        .max_by_key(|&i| (sectors[i].fad, std::cmp::Reverse(i)));
                    self.found = match best {
                        Some(i) => (i as u16, selector as u8, sectors[i].fad),
                        None => (0xFFFF, selector as u8, 0),
                    };
                    events |= hirq::SELECTOR_DONE;
                    None
                }
                None => self.reject(),
            },
            0x56 => {
                let (place, partition, fad) = self.found;
                let high = (partition as u16) << 8 | (fad >> 16) as u16;
                Some(self.short_reply(0, [place, high, fad as u16]))
            }
            0x60 => {
                let put = (c2 >> 8) as u8;
                if low < 4 {
                    self.get_length = low;
                }
                if put < 4 {
                    self.put_length = put;
                }
                events |= hirq::SELECTOR_DONE;
                None
            }
            command @ (0x61 | 0x63) => match self.range(selector, c2, c4) {
                Some(range) => {
                    self.start_transfer(Transfer::Sectors {
                        partition: selector,
                        first: range.start,
                        count: range.len(),
                        sector: 0,
                        offset: 0,
                        delete: command == 0x63,
                        put: false,
                    });
                    events |= hirq::DATA_READY | hirq::HOST_TRANSFER_END;
                    None
                }
                None => {
                    events |= hirq::HOST_TRANSFER_END;
                    self.reject()
                }
            },
            0x62 => {
                events |= hirq::HOST_TRANSFER_END;
                match self.range(selector, c2, c4) {
                    Some(range) => {
                        self.partitions[selector].drain(range);
                        None
                    }
                    None => self.reject(),
                }
            }
            0x64 => {
                let count = c4 as usize;
                if !valid || count > self.free_sectors() {
                    events |= hirq::HOST_TRANSFER_END;
                    self.reject()
                } else {
                    let first = self.partitions[selector].len();
                    let empty = Sector {
                        raw: vec![0; 2352],
                        fad: 0,
                    };
                    self.partitions[selector].extend(vec![empty; count]);
                    self.start_transfer(Transfer::Sectors {
                        partition: selector,
                        first,
                        count,
                        sector: 0,
                        offset: 0,
                        delete: false,
                        put: true,
                    });
                    events |= hirq::DATA_READY;
                    None
                }
            }
            command @ (0x65 | 0x66) => {
                events |= hirq::COPY_DONE;
                match self.range(selector, c2, c4) {
                    Some(range) => {
                        let sectors: Vec<Sector> = if command == 0x65 {
                            self.partitions[selector][range].to_vec()
                        } else {
                            self.partitions[selector].drain(range).collect()
                        };
                        // The target is a filter
                        for sector in sectors {
                            if self.free_sectors() > 0 {
                                self.store(sector, low);
                            }
                        }
                        None
                    }
                    None => self.reject(),
                }
            }
            0x67 => Some(self.short_reply(0, [0; 3])),
            command @ (0x70 | 0x71) => {
                events |= hirq::FILE_DONE;
                let file = (c3 as u32 & 0xFF) << 16 | c4 as u32;
                let done = if command == 0x70 {
                    self.change_directory(file)
                } else {
                    self.read_directory(file)
                };
                match done {
                    Some(()) => None,
                    None => self.reject(),
                }
            }
            0x72 => {
                let count = self.directory.len().saturating_sub(2) as u16;
                // All files are in the list
                let complete = if count < MAX_FILES as u16 { 0x100 } else { 0 };
                let first = self.first_file;
                let rest = [count, complete | (first >> 16) as u16, first as u16];
                Some(self.short_reply(0, rest))
            }
            0x73 => {
                let file = (c3 as u32 & 0xFF) << 16 | c4 as u32;
                let words: Option<VecDeque<u16>> = if file == NO_CHANGE {
                    Some(self.directory.iter().skip(2).flat_map(file_info).collect())
                } else {
                    self.file(file).map(|entry| file_info(&entry).into())
                };
                match words {
                    Some(words) => {
                        let count = words.len() as u16;
                        self.start_transfer(Transfer::Info(words));
                        events |= hirq::DATA_READY;
                        Some(self.short_reply(0, [count, 0, 0]))
                    }
                    None => self.reject(),
                }
            }
            0x74 => {
                let offset = (c1 as u32 & 0xFF) << 16 | c2 as u32;
                match self.file((c3 as u32 & 0xFF) << 16 | c4 as u32) {
                    Some(entry) => {
                        self.connection = selector as u8;
                        self.play_start = entry.fad + offset;
                        self.play_end = entry.fad + entry.size.div_ceil(2048);
                        self.fad = self.play_start;
                        self.max_repeat = 0;
                        self.repeat = 0;
                        self.options = 8;
                        self.start_play();
                        self.playing_file = true;
                        None
                    }
                    None => self.reject(),
                }
            }
            0x75 => {
                if self.disc.is_some() {
                    self.status = status::PAUSE;
                }
                self.playing_file = false;
                self.options = 0;
                self.end_transfer();
                events |= hirq::FILE_DONE;
                None
            }
            0xE0 => {
                // The check of the ring on the disc always succeeds
                if c2 & 0xFF == 0 {
                    self.authenticated = self.disc.is_some();
                    events |= hirq::FILE_DONE | hirq::SECTOR_STORED;
                }
                None
            }
            0xE1 => {
                let kind = if c2 == 0 && self.authenticated { 4 } else { 0 };
                Some(self.short_reply(0, [kind, 0, 0]))
            }
            // Status, open tray, and unknown commands
            _ => None,
        };
        let status = self.reported_status();
        self.reply = reply.unwrap_or_else(|| self.report(status));
        self.hirq |= events;
    }

    fn reject(&self) -> Option<[u16; 4]> {
        Some(self.report(status::REJECT))
    }

    /// Sectors of a partition from an offset and a count, where 0xFFFF means
    /// the last sector and all sectors. None when there are not as many.
    fn range(&self, partition: usize, offset: u16, count: u16) -> Option<std::ops::Range<usize>> {
        let available = self.partitions.get(partition)?.len();
        let start = match offset {
            0xFFFF => available.checked_sub(1)?,
            offset => offset as usize,
        };
        let end = match count {
            0xFFFF => available,
            count => start + count as usize,
        };
        (start < end && end <= available).then_some(start..end)
    }

    fn start_transfer(&mut self, transfer: Transfer) {
        self.end_transfer();
        self.transferred_words = 0;
        self.transfer = transfer;
    }

    fn end_transfer(&mut self) {
        let transfer = std::mem::replace(&mut self.transfer, Transfer::None);
        if let Transfer::Sectors {
            partition,
            first,
            count,
            delete: true,
            ..
        } = transfer
        {
            let sectors = &mut self.partitions[partition];
            let end = (first + count).min(sectors.len());
            sectors.drain(first.min(end)..end);
        }
    }

    fn reset_selectors(&mut self, flags: u8) {
        for (i, filter) in self.filters.iter_mut().enumerate() {
            if flags & 0x80 != 0 {
                filter.other = NOT_CONNECTED;
            }
            if flags & 0x40 != 0 {
                filter.matching = i as u8;
            }
            if flags & 0x10 != 0 {
                filter.reset_conditions();
            }
        }
        if flags & 4 != 0 {
            self.partitions.iter_mut().for_each(Vec::clear);
        }
    }

    // --- Positions ---

    fn leadout(&self) -> u32 {
        self.disc
            .as_ref()
            .map_or(0xFF_FFFF, |disc| disc.leadout() + LBA_OFFSET)
    }

    /// First sectors of a track and of the next one
    fn track_range(&self, number: u8) -> Option<(u32, u32)> {
        let disc = self.disc.as_ref()?;
        let track = disc.track(number)?;
        let end = disc
            .track(number + 1)
            .map_or(self.leadout(), |next| next.start + LBA_OFFSET);
        Some((track.start + LBA_OFFSET, end))
    }

    fn start_play(&mut self) {
        if self.disc.is_none() {
            return;
        }
        // The head takes a moment to arrive
        self.status = status::SEEK;
        self.playing_file = false;
        self.audio.clear();
    }

    /// Positions are sector addresses with bit 23 set, or a track and index.
    fn play(&mut self, start: u32, end: u32, mode: u8) {
        let keep_position = mode & 0x80 != 0;
        if start != NO_CHANGE {
            let position = if start & 0x80_0000 != 0 {
                start & 0x7F_FFFF
            } else {
                let track = ((start >> 8) as u8).max(1);
                self.track_range(track).map_or(LBA_OFFSET, |range| range.0)
            };
            self.play_start = position;
            if !keep_position {
                self.fad = position;
            }
        }
        if end != NO_CHANGE {
            self.play_end = if end & 0x80_0000 != 0 {
                self.play_start + (end & 0x7F_FFFF)
            } else if end == 0 {
                self.leadout()
            } else {
                let track = (end >> 8) as u8;
                self.track_range(track)
                    .map_or(self.leadout(), |range| range.1)
            };
        }
        if mode & 0x7F != 0x7F {
            self.max_repeat = mode & 15;
        }
        self.repeat = 0;
        self.options = 0;
        self.start_play();
    }

    fn seek(&mut self, position: u32) {
        if self.disc.is_none() {
            return;
        }
        self.status = status::PAUSE;
        self.audio.clear();
        if position == NO_CHANGE {
            // Pause at the current position
        } else if position & 0x80_0000 != 0 {
            self.fad = position & 0x7F_FFFF;
        } else if let Some((start, _)) = self.track_range((position >> 8) as u8) {
            self.fad = start;
        } else {
            // Track 0 stops the disc
            self.fad = LBA_OFFSET;
        }
    }

    // --- Information ---

    /// 99 tracks, the first and last track, and the end of the disc
    fn table_of_contents(&self) -> Vec<u32> {
        let mut toc = vec![u32::MAX; 102];
        let Some(disc) = &self.disc else {
            return toc;
        };
        let control = |number: u8| {
            let data = disc.track(number).is_none_or(|track| track.kind.is_data());
            if data {
                0x4100_0000
            } else {
                0x0100_0000
            }
        };
        for track in disc.tracks() {
            if let Some(entry) = toc.get_mut(track.number as usize - 1) {
                *entry = control(track.number) | (track.start + LBA_OFFSET);
            }
        }
        let (first, last) = (disc.first_track(), disc.last_track());
        toc[99] = control(first) | (first as u32) << 16;
        toc[100] = control(last) | (last as u32) << 16;
        toc[101] = control(last) | self.leadout();
        toc
    }

    fn subcode_q(&self) -> Vec<u16> {
        let Some(disc) = &self.disc else {
            return vec![0; 5];
        };
        let track = self.track();
        let start = disc.track(track).map_or(0, |track| track.start) + LBA_OFFSET;
        // These two positions are numbers of sectors, not BCD
        let relative = Msf::from_sectors(self.fad.saturating_sub(start)).to_bcd();
        let absolute = Msf::from_sectors(self.fad).to_bcd();
        let control = if self.at_audio() { 0x01 } else { 0x41 };
        let track = ((track / 10) << 4) | (track % 10);
        let bytes = [
            control,
            track,
            1,
            relative[0],
            relative[1],
            relative[2],
            0,
            absolute[0],
            absolute[1],
            absolute[2],
        ];
        let words = bytes.as_chunks::<2>().0.iter();
        words.map(|&pair| u16::from_be_bytes(pair)).collect()
    }

    // --- File system ---

    fn file(&self, number: u32) -> Option<FileEntry> {
        let index = match number {
            0 | 1 => number,
            _ => number.checked_sub(self.first_file)? + 2,
        };
        self.directory.get(index as usize).copied()
    }

    /// Go to a directory from the list, or to the root (0xFFFFFF).
    fn change_directory(&mut self, file: u32) -> Option<()> {
        self.current_directory = if file == NO_CHANGE {
            let descriptor = self.read_sector(16 + LBA_OFFSET)?;
            let (root, _) = parse_record(descriptor.user_data().get(156..190)?)?;
            (root.fad, root.size)
        } else {
            let entry = self.file(file)?;
            if entry.attributes & 2 == 0 {
                return None;
            }
            (entry.fad, entry.size)
        };
        self.read_directory(2)
    }

    /// Read the list of files, beginning with a number.
    fn read_directory(&mut self, first: u32) -> Option<()> {
        let (start, size) = self.current_directory;
        if start == 0 {
            return None;
        }
        let first = first.max(2);
        let mut entries = Vec::new();
        for fad in start..start + size.div_ceil(2048).min(1024) {
            let sector = self.read_sector(fad)?;
            let mut data = sector.user_data();
            // Records do not continue in the next sector
            while let Some((entry, length)) = parse_record(data) {
                entries.push(entry);
                data = &data[length..];
            }
        }
        let skip = first as usize - 2;
        let special = entries.iter().take(2);
        let files = entries.iter().skip(2 + skip).take(MAX_FILES);
        self.directory = special.chain(files).copied().collect();
        self.first_file = first;
        Some(())
    }

    /// Text about the state, for the debugger
    pub fn describe(&self) -> String {
        format!(
            "status {:02X}, FAD {} to {}, HIRQ {:04X} mask {:04X}, last command {:04X?}, \
             {} sectors free",
            self.status,
            self.fad,
            self.play_end,
            self.hirq,
            self.hirq_mask,
            self.command,
            self.free_sectors()
        )
    }
}

fn file_info(entry: &FileEntry) -> [u16; 6] {
    [
        (entry.fad >> 16) as u16,
        entry.fad as u16,
        (entry.size >> 16) as u16,
        entry.size as u16,
        u16::from_be_bytes([entry.gap, entry.unit]),
        u16::from_be_bytes([entry.number, entry.attributes]),
    ]
}

/// Parse a directory record. Returns its length too.
fn parse_record(data: &[u8]) -> Option<(FileEntry, usize)> {
    let length = *data.first()? as usize;
    if length < 34 || length > data.len() {
        return None;
    }
    // Numbers are stored in both byte orders
    let number =
        |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    let mut entry = FileEntry {
        fad: number(6) + LBA_OFFSET,
        size: number(14),
        unit: data[26],
        gap: data[27],
        number: 0,
        attributes: data[25] & 2,
    };
    // Extension of CD-ROM XA after the name
    let name_length = data[32] as usize;
    let extension = 33 + name_length + (1 - name_length % 2);
    if let Some(extension) = data[..length].get(extension..extension + 14) {
        if &extension[6..8] == b"XA" {
            entry.attributes |= extension[4] & 0xF8;
            entry.number = extension[8];
        }
    }
    Some((entry, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: u32 = 28_636_360;

    /// A disc with a file system that has one file, "A.BIN", at sector 20
    fn disc() -> Disc {
        let mut image = vec![0u8; 2048 * 40];
        let record = |lba: u32, size: u32, flags: u8, name: &[u8]| {
            let mut record = vec![0u8; 33 + name.len() + (1 - name.len() % 2)];
            record[0] = record.len() as u8;
            record[2..6].copy_from_slice(&lba.to_le_bytes());
            record[6..10].copy_from_slice(&lba.to_be_bytes());
            record[10..14].copy_from_slice(&size.to_le_bytes());
            record[14..18].copy_from_slice(&size.to_be_bytes());
            record[25] = flags;
            record[32] = name.len() as u8;
            record[33..33 + name.len()].copy_from_slice(name);
            record
        };
        let start = 16 * 2048;
        image[start] = 1;
        image[start + 1..start + 6].copy_from_slice(b"CD001");
        let root = record(18, 2048, 2, &[0]);
        image[start + 156..start + 156 + root.len()].copy_from_slice(&root);
        let mut directory = root;
        directory.extend(record(18, 2048, 2, &[1]));
        directory.extend(record(20, 5000, 0, b"A.BIN;1"));
        image[18 * 2048..18 * 2048 + directory.len()].copy_from_slice(&directory);
        for (i, byte) in image[20 * 2048..].iter_mut().enumerate() {
            *byte = (i / 2048 + 1) as u8;
        }
        Disc::from_iso(Box::new(image)).expect("valid image")
    }

    fn command(cd: &mut CdBlock, words: [u16; 4]) -> [u16; 4] {
        cd.write_register(0x08, !hirq::COMMAND_OK);
        for (i, word) in words.into_iter().enumerate() {
            cd.write_register(0x18 + i as u32 * 4, word);
        }
        cd.advance(COMMAND_TIME, HZ);
        assert_ne!(cd.read_register(0x08) & hirq::COMMAND_OK, 0);
        std::array::from_fn(|i| cd.read_register(0x18 + i as u32 * 4))
    }

    fn with_disc() -> CdBlock {
        let mut cd = CdBlock::new();
        assert_eq!(cd.read_register(0x18), 0x0043);
        cd.set_disc(Some(disc()));
        cd
    }

    #[test]
    fn table_of_contents() {
        let mut cd = with_disc();
        assert_eq!(command(&mut cd, [0x200, 0, 0, 0]), [0x100, 0xCC, 0, 0]);
        let toc: Vec<u16> = (0..0xCC).map(|_| cd.read_data()).collect();
        assert_eq!(toc[..3], [0x4100, 150, 0xFFFF]);
        assert_eq!(toc[198..204], [0x4101, 0, 0x4101, 0, 0x4100, 190]);
        assert_eq!(command(&mut cd, [0x600, 0, 0, 0])[1], 0xCC);
    }

    #[test]
    fn reads_a_file() {
        let mut cd = with_disc();
        // Root directory, and the information about file 2
        let reply = command(&mut cd, [0x7000, 0, 0x00FF, 0xFFFF]);
        assert_eq!(reply[0] >> 8, 1);
        assert_eq!(command(&mut cd, [0x7200, 0, 0, 0])[1..], [1, 0x100, 2]);
        command(&mut cd, [0x7300, 0, 0, 2]);
        let info: Vec<u16> = (0..6).map(|_| cd.read_data()).collect();
        assert_eq!(info, [0, 170, 0, 5000, 0, 0]);

        command(&mut cd, [0x7400, 0, 0x0000, 2]);
        cd.write_register(0x08, 0);
        for _ in 0..HZ / 50 / 1000 * 3 {
            cd.advance(1000, HZ);
        }
        assert_ne!(cd.read_register(0x08) & hirq::FILE_DONE, 0);
        assert_eq!(command(&mut cd, [0x5100, 0, 0, 0])[3], 3);
        command(&mut cd, [0x6300, 0, 0, 0xFFFF]);
        let words: Vec<u16> = (0..3 * 1024).map(|_| cd.read_data()).collect();
        assert_eq!((words[0], words[1024], words[3071]), (0x101, 0x202, 0x303));
        assert_eq!(cd.read_data(), 0xFFFF);
        assert_eq!(command(&mut cd, [0x600, 0, 0, 0])[1], 3 * 1024);
        assert_eq!(command(&mut cd, [0x5000, 0, 0, 0])[1], 200);
    }

    #[test]
    fn filter_by_range() {
        let mut cd = with_disc();
        command(&mut cd, [0x4000, 160, 0x0300, 2]); // filter 3: sectors 160, 161
        command(&mut cd, [0x4440, 0, 0x0300, 0]);
        command(&mut cd, [0x4603, 0x05FF, 0x0300, 0]); // to partition 5
        command(&mut cd, [0x3000, 0, 0x0300, 0]);
        command(&mut cd, [0x1080, 158, 0x0080, 8]);
        for _ in 0..HZ / 10 / 1000 {
            cd.advance(1000, HZ);
        }
        assert_ne!(cd.read_register(0x08) & hirq::PLAY_END, 0);
        assert_eq!(command(&mut cd, [0x5100, 0, 0x0500, 0])[3], 2);
        assert_eq!(command(&mut cd, [0x5400, 1, 0x0500, 0])[1], 161);
        // More sectors than there are
        assert_eq!(command(&mut cd, [0x6100, 0, 0x0500, 3])[0] >> 8, 0xFF);
    }

    #[test]
    fn searches_for_an_address() {
        let mut cd = with_disc();
        command(&mut cd, [0x3000, 0, 0x0200, 0]);
        command(&mut cd, [0x1080, 160, 0x0080, 5]);
        for _ in 0..HZ / 10 / 1000 {
            cd.advance(1000, HZ);
        }
        command(&mut cd, [0x5500, 0, 0x0200, 162]);
        let found = command(&mut cd, [0x5600, 0, 0, 0]);
        assert_eq!(found[1..], [2, 0x0200, 162]);
        command(&mut cd, [0x5500, 1, 0x0200, 500]);
        assert_eq!(command(&mut cd, [0x5600, 0, 0, 0])[1..], [4, 0x0200, 164]);
        // Before the first one, and in an empty partition
        command(&mut cd, [0x5500, 0, 0x0200, 159]);
        assert_eq!(command(&mut cd, [0x5600, 0, 0, 0])[1], 0xFFFF);
        assert_eq!(command(&mut cd, [0x5500, 0, 0x0300, 160])[0] >> 8, 0xFF);
    }

    #[test]
    fn scanning_jumps() {
        let mut cd = CdBlock::new();
        let image = vec![0u8; 2048 * 1000];
        cd.set_disc(Some(Disc::from_iso(Box::new(image)).unwrap()));
        let sectors = |cd: &mut CdBlock, count: u32| {
            for _ in 0..count * 100 {
                cd.advance(HZ / 7500 + 1, HZ);
            }
        };
        command(&mut cd, [0x1080, 200, 0x0080, 800]);
        command(&mut cd, [0x1200, 0, 0, 0]);
        sectors(&mut cd, 12);
        assert_eq!(cd.status, status::SCAN);
        assert!((500..620).contains(&cd.fad), "{}", cd.fad);
        command(&mut cd, [0x1201, 0, 0, 0]);
        sectors(&mut cd, 30);
        assert!((150..260).contains(&cd.fad), "{}", cd.fad);
        // Forward to the end
        command(&mut cd, [0x1200, 0, 0, 0]);
        sectors(&mut cd, 40);
        assert_eq!(cd.status, status::PAUSE);
        assert_eq!(command(&mut cd, [0x1202, 0, 0, 0])[0] >> 8, 0xFF);
    }

    #[test]
    fn without_a_disc() {
        let mut cd = CdBlock::new();
        assert_eq!(
            command(&mut cd, [0, 0, 0, 0]),
            [0x07FF, 0xFFFF, 0xFFFF, 0xFFFF]
        );
        assert_eq!(command(&mut cd, [0xE100, 0, 0, 0])[1], 0);
    }
}

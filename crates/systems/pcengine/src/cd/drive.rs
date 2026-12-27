//! The CD-ROM drive: a SCSI target with a few commands of NEC's own
//!
//! | Command | |
//! | --- | --- |
//! | `$00` | Test unit ready |
//! | `$03` | Request sense |
//! | `$08` | Read sectors |
//! | `$D8` | Search a place for playing |
//! | `$D9` | Play until a place |
//! | `$DA` | Pause |
//! | `$DD` | Read subchannel Q |
//! | `$DE` | Read the table of contents |
//!
//! Time passes in samples of the CD's sound, 588 for a sector.

use emu_core::optical::{msf, Disc, Msf, AUDIO_FRAMES};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;

/// Lines of the bus, as the status register shows them
pub mod line {
    pub const BSY: u8 = 0x80;
    pub const REQ: u8 = 0x40;
    pub const MSG: u8 = 0x20;
    pub const CD: u8 = 0x10;
    pub const IO: u8 = 0x08;
}

const SECTOR: usize = 2048;
/// Sectors that the drive reads ahead when the console is slow
const BUFFER_SECTORS: usize = 4;

const SAMPLES_PER_SECTOR: u32 = AUDIO_FRAMES as u32;
const SAMPLES_PER_MS: u32 = 44;
/// Until the drive answers a command that needs nothing from the disc
const ANSWER_TIME: u32 = 4;
/// From an abort to the status
const ABORT_TIME: u32 = 5 * SAMPLES_PER_MS;
/// So many sectors ahead, the drive just waits for the place.
const NEAR: u32 = 8;
// TODO: Measure a real drive. This gives about half a second on average.
const SHORT_SEEK: u32 = 200 * SAMPLES_PER_MS;
const FULL_SEEK: u32 = 800 * SAMPLES_PER_MS;
/// Sectors on a disc of 74 minutes
const FULL_DISC: u32 = 333_000;

const GOOD: u8 = 0;
const CHECK_CONDITION: u8 = 2;

/// Error codes that `$03` gives
mod error {
    pub const NONE: u8 = 0;
    pub const NO_DISC: u8 = 0x0B;
    pub const NOT_AUDIO: u8 = 0x1C;
    pub const NOT_DATA: u8 = 0x1D;
    pub const BAD_COMMAND: u8 = 0x20;
    pub const BAD_ADDRESS: u8 = 0x21;
    pub const BAD_PARAMETER: u8 = 0x22;
    pub const BAD_PLAY: u8 = 0x2C;
}

/// What the bus is used for
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Free,
    Command,
    /// The drive has the bus, but nothing to send yet.
    Busy,
    DataIn,
    Status,
    MessageIn,
}

/// What the drive does while the bus is busy
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Job {
    #[default]
    None,
    /// Give this status when the time is up.
    Finish(u8),
    /// Send an answer when the time is up.
    Answer,
    Read,
    /// The command to play is done when the sound is.
    Play,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Audio {
    #[default]
    Stopped,
    /// Moving to the place
    Seeking,
    Playing,
    Paused,
}

/// What happens at the end of the part that plays
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum AtEnd {
    #[default]
    Stop,
    Repeat,
}

/// The drive
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Drive {
    #[serde(skip)]
    disc: Option<Arc<Disc>>,
    phase: Phase,
    /// The drive wants a byte, or has one.
    request: bool,
    /// The console has taken or given it.
    acknowledge: bool,
    command: Vec<u8>,
    data: VecDeque<u8>,
    status: u8,
    error: u8,
    job: Job,
    /// Samples until the job goes on
    wait: u32,

    /// Sectors to read
    next: u32,
    left: u32,

    audio: Audio,
    /// Samples until the head is in place
    seek: u32,
    /// The part that plays
    start: u32,
    end: u32,
    at_end: AtEnd,
    /// Where the head is, and the sample in the sector
    position: u32,
    frame: usize,
    #[serde(skip)]
    sector: Vec<[i16; 2]>,
}

impl Drive {
    pub fn disc(&self) -> Option<&Arc<Disc>> {
        self.disc.as_ref()
    }

    /// Put in or take out a disc.
    pub fn set_disc(&mut self, disc: Option<Arc<Disc>>) {
        self.disc = disc;
        self.reset();
    }

    /// The reset line, or the power
    pub fn reset(&mut self) {
        *self = Self {
            disc: self.disc.take(),
            ..Self::default()
        };
    }

    /// Continue from a state, with the disc that is in the drive.
    pub fn restore(&mut self, state: Self) {
        *self = Self {
            disc: self.disc.take(),
            ..state
        };
        self.frame = self.frame.min(AUDIO_FRAMES - 1);
    }

    pub fn is_playing(&self) -> bool {
        self.audio == Audio::Playing
    }

    // --- The bus ---

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The lines that the drive controls, see [`line`]
    pub fn lines(&self) -> u8 {
        let phase = match self.phase {
            Phase::Free => return 0,
            Phase::Command => line::CD,
            Phase::Busy if self.job == Job::Read => line::IO,
            Phase::Busy => 0,
            Phase::DataIn => line::IO,
            Phase::Status => line::CD | line::IO,
            Phase::MessageIn => line::CD | line::IO | line::MSG,
        };
        let request = if self.request { line::REQ } else { 0 };
        line::BSY | request | phase
    }

    /// The byte that the drive holds on the bus
    pub fn output(&self) -> Option<u8> {
        match self.phase {
            Phase::DataIn => self.data.front().copied(),
            Phase::Status => Some(self.status),
            Phase::MessageIn => Some(0),
            _ => None,
        }
    }

    /// A byte of a sector or an answer waits.
    pub fn has_data(&self) -> bool {
        self.phase == Phase::DataIn && self.request
    }

    /// The console wants the bus. When the drive is busy it gives up what it does.
    pub fn select(&mut self) {
        match self.phase {
            Phase::Free => {
                self.command.clear();
                self.ask(Phase::Command);
            }
            Phase::Busy | Phase::DataIn => {
                self.data.clear();
                self.left = 0;
                self.request = false;
                self.phase = Phase::Busy;
                self.job = Job::Finish(GOOD);
                self.wait = ABORT_TIME;
            }
            _ => {}
        }
    }

    fn ask(&mut self, phase: Phase) {
        self.phase = phase;
        self.request = !self.acknowledge;
    }

    /// The acknowledge line. `bus` is what the console has put on the data lines.
    pub fn set_acknowledge(&mut self, on: bool, bus: u8) {
        if on == self.acknowledge {
            return;
        }
        self.acknowledge = on;
        if on {
            if self.request {
                self.request = false;
                self.take_byte(bus);
            }
        } else {
            self.next_byte();
        }
    }

    /// The byte has been taken without the line.
    pub fn skip_byte(&mut self) {
        if self.has_data() && !self.acknowledge {
            self.take_byte(0);
            self.next_byte();
        }
    }

    fn take_byte(&mut self, bus: u8) {
        match self.phase {
            Phase::Command => self.command.push(bus),
            Phase::DataIn => {
                self.data.pop_front();
            }
            _ => {}
        }
    }

    /// The byte is over: ask for the next one, or go on to the next phase.
    fn next_byte(&mut self) {
        match self.phase {
            Phase::Command => {
                let length = match self.command.first() {
                    Some(0x00..=0x1F) => 6,
                    _ => 10,
                };
                if self.command.len() < length {
                    self.request = true;
                } else {
                    self.phase = Phase::Busy;
                    self.request = false;
                    self.execute();
                }
            }
            Phase::DataIn if !self.data.is_empty() => self.request = true,
            Phase::DataIn if self.job == Job::Read && self.left > 0 => {
                self.phase = Phase::Busy;
                self.request = false;
            }
            Phase::DataIn => self.finish(GOOD),
            Phase::Status => self.ask(Phase::MessageIn),
            Phase::MessageIn => {
                self.phase = Phase::Free;
                self.request = false;
            }
            Phase::Free | Phase::Busy => {}
        }
    }

    fn finish(&mut self, status: u8) {
        self.job = Job::None;
        self.status = status;
        self.ask(Phase::Status);
    }

    // --- Commands ---

    fn execute(&mut self) {
        let code = self.command[0];
        self.wait = ANSWER_TIME;
        self.data.clear();
        if code != 0x03 {
            self.error = error::NONE;
        }
        let result = match code {
            0x00 => self.disc_or_error().map(|_| Job::Finish(GOOD)),
            0x03 => Ok(self.request_sense()),
            0x08 => self.read(),
            0xD8 => self.search(),
            0xD9 => self.play(),
            0xDA => self.pause(),
            0xDD => self.subchannel(),
            0xDE => self.contents(),
            _ => Err(error::BAD_COMMAND),
        };
        self.job = result.unwrap_or_else(|error| {
            self.error = error;
            Job::Finish(CHECK_CONDITION)
        });
    }

    fn disc_or_error(&self) -> Result<Arc<Disc>, u8> {
        self.disc.clone().ok_or(error::NO_DISC)
    }

    fn answer(&mut self, data: &[u8]) -> Job {
        self.data.extend(data);
        Job::Answer
    }

    fn request_sense(&mut self) -> Job {
        let mut sense = [0; 18];
        if self.error != error::NONE {
            sense[0] = 0x70;
        }
        sense[7] = 10;
        // The system card reads ten bytes, and finds the error in the last one.
        sense[9] = self.error;
        sense[12] = self.error;
        let count = match self.command[4] {
            0 => 4,
            count => usize::from(count).min(sense.len()),
        };
        self.error = error::NONE;
        self.answer(&sense[..count])
    }

    fn read(&mut self) -> Result<Job, u8> {
        let disc = self.disc_or_error()?;
        let first =
            u32::from_be_bytes([0, self.command[1] & 0x1F, self.command[2], self.command[3]]);
        let count = match self.command[4] {
            0 => 256,
            count => count.into(),
        };
        if first + count > disc.leadout() {
            return Err(error::BAD_ADDRESS);
        }
        if !disc.track_at(first).is_some_and(|t| t.kind.is_data()) {
            return Err(error::NOT_DATA);
        }
        self.audio = Audio::Stopped;
        self.wait = self.seek_time(first) + SAMPLES_PER_SECTOR;
        self.next = first;
        self.left = count;
        Ok(Job::Read)
    }

    /// The place in a command for sound
    fn place(&self, disc: &Disc) -> Result<u32, u8> {
        let command = &self.command;
        let place = match command[9] & 0xC0 {
            0x00 => u32::from_be_bytes([0, command[3], command[4], command[5]]),
            0x40 => {
                let time = Msf::from_bcd(command[2], command[3], command[4]);
                time.to_lba()
            }
            0x80 => match msf::from_bcd(command[2]) {
                track if track > disc.last_track() => disc.leadout(),
                track => disc
                    .track(track.max(disc.first_track()))
                    .map_or(0, |t| t.start),
            },
            _ => return Err(error::BAD_PARAMETER),
        };
        Ok(place.min(disc.leadout()))
    }

    fn search(&mut self) -> Result<Job, u8> {
        let disc = self.disc_or_error()?;
        let start = self.place(&disc)?;
        if disc.track_at(start).is_some_and(|t| t.kind.is_data()) {
            return Err(error::NOT_AUDIO);
        }
        self.start = start;
        self.end = disc.leadout();
        self.at_end = AtEnd::Stop;
        self.move_to(start);
        self.wait = self.seek;
        self.audio = match self.command[1] {
            0 => Audio::Paused,
            _ => Audio::Seeking,
        };
        Ok(Job::Finish(GOOD))
    }

    fn play(&mut self) -> Result<Job, u8> {
        let disc = self.disc_or_error()?;
        self.end = self.place(&disc)?;
        let mode = self.command[1] & 3;
        if mode == 0 {
            self.audio = Audio::Stopped;
            return Ok(Job::Finish(GOOD));
        }
        if self.audio == Audio::Stopped {
            return Err(error::BAD_PLAY);
        }
        if self.audio == Audio::Paused {
            self.audio = Audio::Playing;
        }
        self.at_end = match mode {
            1 => AtEnd::Repeat,
            _ => AtEnd::Stop,
        };
        Ok(match mode {
            2 => Job::Play,
            _ => Job::Finish(GOOD),
        })
    }

    fn pause(&mut self) -> Result<Job, u8> {
        self.disc_or_error()?;
        if self.audio == Audio::Stopped {
            return Err(error::BAD_PLAY);
        }
        self.audio = Audio::Paused;
        Ok(Job::Finish(GOOD))
    }

    fn subchannel(&mut self) -> Result<Job, u8> {
        let disc = self.disc_or_error()?;
        let position = disc.subq(self.position);
        let state = match self.audio {
            Audio::Playing | Audio::Seeking => 0,
            Audio::Paused => 2,
            Audio::Stopped => 3,
        };
        let track = match position.track {
            0xAA => 0xAA,
            track => msf::to_bcd(track),
        };
        let mut data = vec![state, position.control << 4 | 1, track, position.index];
        data.extend(position.relative.to_bcd());
        data.extend(position.absolute.to_bcd());
        Ok(self.answer(&data))
    }

    fn contents(&mut self) -> Result<Job, u8> {
        let disc = self.disc_or_error()?;
        let place = |lba, control| {
            let [minute, second, frame] = Msf::from_lba(lba).to_bcd();
            [minute, second, frame, control]
        };
        let data = match (self.command[1], self.command[2]) {
            (0, _) => {
                let [first, last] = [disc.first_track(), disc.last_track()].map(msf::to_bcd);
                [first, last, 0, 0]
            }
            (1, _) => place(disc.leadout(), 0),
            (2, 0xAA) => place(disc.leadout(), 4),
            (2, track) => {
                let number = msf::from_bcd(track).max(disc.first_track());
                let track = disc.track(number).ok_or(error::BAD_PARAMETER)?;
                place(track.start, if track.kind.is_data() { 4 } else { 0 })
            }
            _ => return Err(error::BAD_PARAMETER),
        };
        Ok(self.answer(&data))
    }

    // --- Time ---

    /// Samples until the head is at a sector
    fn seek_time(&self, to: u32) -> u32 {
        let distance = to.abs_diff(self.position);
        if to >= self.position && distance <= NEAR {
            distance * SAMPLES_PER_SECTOR
        } else {
            let part = u64::from(distance.min(FULL_DISC)) * u64::from(FULL_SEEK - SHORT_SEEK);
            SHORT_SEEK + (part / u64::from(FULL_DISC)) as u32
        }
    }

    fn move_to(&mut self, place: u32) {
        self.seek = self.seek_time(place);
        self.position = place;
        self.frame = 0;
        self.sector.clear();
    }

    /// The next sample of the sound, left and right
    pub fn sample(&mut self) -> [i16; 2] {
        if self.phase == Phase::Busy || self.job == Job::Read {
            self.work();
        }
        match self.audio {
            Audio::Seeking | Audio::Paused if self.seek > 0 => self.seek -= 1,
            Audio::Seeking => self.audio = Audio::Playing,
            Audio::Playing if self.seek > 0 => self.seek -= 1,
            Audio::Playing => return self.play_sample(),
            _ => {}
        }
        [0; 2]
    }

    fn work(&mut self) {
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        match self.job {
            Job::Finish(status) => self.finish(status),
            Job::Answer => {
                self.job = Job::None;
                self.ask(Phase::DataIn);
            }
            Job::Read => self.read_sector(),
            Job::Play | Job::None => {}
        }
    }

    fn read_sector(&mut self) {
        if self.left == 0 || self.data.len() > (BUFFER_SECTORS - 1) * SECTOR {
            return;
        }
        let sector = self.disc.as_ref().map(|disc| disc.read_data(self.next));
        let mut sector = sector.and_then(Result::ok).unwrap_or_default();
        sector.resize(SECTOR, 0);
        self.data.extend(sector);
        self.next += 1;
        self.left -= 1;
        self.position = self.next;
        self.wait = SAMPLES_PER_SECTOR - 1;
        if self.phase == Phase::Busy {
            self.ask(Phase::DataIn);
        }
    }

    fn play_sample(&mut self) -> [i16; 2] {
        if self.position >= self.end {
            match self.at_end {
                AtEnd::Repeat if self.start < self.end => {
                    self.move_to(self.start);
                    return [0; 2];
                }
                _ => self.audio = Audio::Stopped,
            }
            if self.job == Job::Play {
                self.finish(GOOD);
            }
            return [0; 2];
        }
        if self.sector.is_empty() {
            self.sector = match &self.disc {
                Some(disc) => disc.read_audio(self.position),
                None => vec![[0; 2]; AUDIO_FRAMES],
            };
        }
        let sample = self.sector[self.frame];
        self.frame += 1;
        if self.frame == AUDIO_FRAMES {
            self.frame = 0;
            self.position += 1;
            self.sector.clear();
        }
        sample
    }
}

//! The CD-ROM drive behind an ATAPI interface: packet commands, sense data
//! and playing of audio tracks. It is also the one on USB ([`crate::usb::cdrom`]), which
//! takes the same commands.
//!
//! References: SFF-8020i revision 2.6 (command set, mode pages); SCSI MMC
//! (READ CD).

use crate::optical::{Disc, Msf, AUDIO_FRAMES};
use std::collections::VecDeque;

/// Bytes in a command packet
pub const PACKET_SIZE: usize = 12;

const SAMPLE_RATE: u64 = 44_100;
/// Audio that nobody fetched is dropped after this many frames
const MAX_AUDIO: usize = SAMPLE_RATE as usize;

/// Speed of the drive: 24 times 75 sectors per second
const SECTOR_NS: u64 = 1_000_000_000 / (75 * 24);
/// A typical seek
const SEEK_NS: u64 = 10_000_000;

// Sense keys
const NOT_READY: u8 = 2;
const MEDIUM_ERROR: u8 = 3;
const ILLEGAL_REQUEST: u8 = 5;
const UNIT_ATTENTION: u8 = 6;

// Audio status
const PLAYING: u8 = 0x11;
const PAUSED: u8 = 0x12;
const COMPLETED: u8 = 0x13;
const NO_AUDIO: u8 = 0x15;

/// What the interface does after a packet
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Execution {
    Done,
    /// With this sense key
    Failed(u8),
    /// The answer is ready ([`Cdrom::take_data`])
    Data,
    /// The answer comes after some time
    Wait(u64),
    /// The host sends this many bytes ([`Cdrom::receive`])
    Receive(usize),
}

/// How long the tray is open when a disc is changed. Windows XP looks every second.
const TRAY_NS: u64 = 3_000_000_000;

/// Sense key, additional sense code
type Sense = (u8, u8);

/// Which parts of the sectors READ CD returns
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Part {
    /// 2048 bytes
    Data,
    /// The part of the raw sector from an offset with a length
    Raw(usize, usize),
}

impl Part {
    fn size(self) -> usize {
        match self {
            Part::Data => 2048,
            Part::Raw(_, n) => n,
        }
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Cdrom {
    /// Not saved: the disc is put back after loading a state
    #[serde(skip)]
    disc: Option<Disc>,
    /// Time until the tray is closed after a change of discs. The machine sees no disc
    /// until then.
    #[serde(default)]
    tray_ns: u64,
    sense: Sense,
    /// Media changed or reset, not reported yet
    attention: Option<u8>,
    /// Answer waiting for the host
    data: VecDeque<u8>,
    /// Sectors still to read for the answer
    next: u32,
    left: u32,
    part: Part,
    /// Bytes before the pages in the data of MODE SELECT
    mode_header: usize,
    audio_status: u8,
    /// Position and end of playing
    lba: u32,
    end: u32,
    /// The sector that is playing, and the frame in it
    sector: Vec<[i16; 2]>,
    frame: usize,
    clock: u64,
    audio: VecDeque<[i16; 2]>,
    /// Left and right volume of the audio output (mode page 0Eh)
    volume: [u8; 2],
}

impl Default for Cdrom {
    fn default() -> Self {
        Self {
            disc: None,
            tray_ns: 0,
            sense: (0, 0),
            attention: None,
            data: VecDeque::new(),
            next: 0,
            left: 0,
            part: Part::Data,
            mode_header: 0,
            audio_status: NO_AUDIO,
            lba: 0,
            end: 0,
            sector: Vec::new(),
            frame: 0,
            clock: 0,
            audio: VecDeque::new(),
            volume: [0xFF; 2],
        }
    }
}

impl Cdrom {
    /// Put in or take out the disc. When there is one already, the tray is open for a
    /// moment: Windows only looks for a new disc after the drive was empty.
    pub fn set_disc(&mut self, disc: Option<Disc>) {
        let change = disc.is_some() && (self.disc.is_some() || self.tray_ns > 0);
        self.tray_ns = if change { TRAY_NS } else { 0 };
        self.disc = disc;
        self.attention = Some(0x28);
        self.stop_audio(NO_AUDIO);
        self.data.clear();
        self.left = 0;
        self.lba = 0;
    }

    /// Put the disc back into a drive from a save state, which was saved
    /// with this disc in it. The program in the machine notices nothing.
    pub fn put_back(&mut self, disc: Option<Disc>) {
        self.disc = disc;
    }

    /// Take the disc out without telling the machine, to put it into the
    /// drive of a save state
    pub fn remove_disc(&mut self) -> Option<Disc> {
        self.disc.take()
    }

    pub fn disc(&self) -> Option<&Disc> {
        self.disc.as_ref()
    }

    pub fn take_disc(&mut self) -> Option<Disc> {
        let disc = self.disc.take();
        self.set_disc(None);
        disc
    }

    pub(crate) fn reset(&mut self) {
        self.stop_audio(NO_AUDIO);
        self.volume = [0xFF; 2];
        self.sense = (0, 0);
        self.tray_ns = 0;
    }

    /// Whether time has to pass for the drive
    pub(super) fn busy(&self) -> bool {
        self.is_playing() || self.tray_ns > 0
    }

    // ------------------------------------------------------------------
    // Audio
    // ------------------------------------------------------------------

    pub fn is_playing(&self) -> bool {
        self.audio_status == PLAYING
    }

    /// The next stereo frame at 44.1 kHz of the drive's audio output
    pub fn audio_frame(&mut self) -> [i16; 2] {
        let Some(frame) = self.audio.pop_front() else {
            return [0; 2];
        };
        std::array::from_fn(|i| (frame[i] as i32 * self.volume[i] as i32 / 255) as i16)
    }

    /// Whether audio waits to be fetched
    pub fn has_audio(&self) -> bool {
        !self.audio.is_empty()
    }

    fn stop_audio(&mut self, status: u8) {
        self.audio_status = status;
        self.sector.clear();
        self.frame = 0;
        self.audio.clear();
    }

    fn play(&mut self, start: u32, end: u32) -> Result<Execution, Sense> {
        let disc = self.disc.as_ref().ok_or((NOT_READY, 0x3A))?;
        if start >= disc.leadout() {
            return Err((ILLEGAL_REQUEST, 0x21));
        }
        if disc.track_at(start).is_some_and(|t| t.kind.is_data()) {
            // Illegal mode for this track
            return Err((ILLEGAL_REQUEST, 0x64));
        }
        let end = end.min(disc.leadout());
        self.stop_audio(if start < end { PLAYING } else { COMPLETED });
        self.lba = start;
        self.end = end;
        self.clock = 0;
        Ok(Execution::Done)
    }

    /// Close the tray, and let the disc turn while audio plays
    pub(crate) fn advance(&mut self, ns: u64) {
        if self.tray_ns > 0 {
            self.tray_ns = self.tray_ns.saturating_sub(ns);
            if self.tray_ns == 0 {
                self.attention = Some(0x28);
            }
        }
        if self.audio_status != PLAYING {
            return;
        }
        self.clock += ns * SAMPLE_RATE;
        while self.clock >= 1_000_000_000 {
            self.clock -= 1_000_000_000;
            if self.frame == self.sector.len() {
                if !self.sector.is_empty() {
                    self.lba += 1;
                }
                self.frame = 0;
                if self.lba >= self.end {
                    self.audio_status = COMPLETED;
                    self.sector.clear();
                    return;
                }
                self.sector = self.read_audio(self.lba);
            }
            if self.audio.len() >= MAX_AUDIO {
                self.audio.pop_front();
            }
            self.audio.push_back(self.sector[self.frame]);
            self.frame += 1;
        }
    }

    fn read_audio(&self, lba: u32) -> Vec<[i16; 2]> {
        match &self.disc {
            Some(disc) => disc.read_audio(lba),
            None => vec![[0; 2]; AUDIO_FRAMES],
        }
    }

    // ------------------------------------------------------------------
    // Data for the host
    // ------------------------------------------------------------------

    /// Time until the next part of the answer
    pub(super) fn next_data_ns(&self) -> u64 {
        if self.data.is_empty() && self.left > 0 {
            SECTOR_NS
        } else {
            0
        }
    }

    /// The next part of the answer, at most `limit` bytes; empty at the end.
    /// An error is a sense key.
    pub(crate) fn take_data(&mut self, limit: usize) -> Result<Vec<u8>, u8> {
        while self.data.len() < limit && self.left > 0 {
            // Whole sectors, as long as they fit
            if !self.data.is_empty() && self.data.len() + self.part.size() > limit {
                break;
            }
            let Some(sector) = self.read(self.next) else {
                self.left = 0;
                self.data.clear();
                self.sense = (MEDIUM_ERROR, 0x11);
                return Err(MEDIUM_ERROR);
            };
            self.data.extend(sector);
            self.next += 1;
            self.left -= 1;
        }
        let n = self.data.len().min(limit);
        Ok(self.data.drain(..n).collect())
    }

    fn read(&self, lba: u32) -> Option<Vec<u8>> {
        let disc = self.disc.as_ref()?;
        match self.part {
            Part::Data => {
                let mut data = disc.read_data(lba).ok()?;
                data.resize(2048, 0);
                Some(data)
            }
            Part::Raw(from, n) => Some(disc.read_sector(lba).ok()?.0[from..from + n].to_vec()),
        }
    }

    fn answer(&mut self, data: Vec<u8>, allocated: usize) -> Result<Execution, Sense> {
        self.data = data.into();
        self.data.truncate(allocated);
        self.left = 0;
        Ok(if self.data.is_empty() {
            Execution::Done
        } else {
            Execution::Data
        })
    }

    fn read_sectors(&mut self, lba: u32, count: u32, part: Part) -> Result<Execution, Sense> {
        let disc = self.disc.as_ref().ok_or((NOT_READY, 0x3A))?;
        if count == 0 {
            return Ok(Execution::Done);
        }
        if lba >= disc.leadout() || count > disc.leadout() - lba {
            return Err((ILLEGAL_REQUEST, 0x21));
        }
        let audio = disc.track_at(lba).is_some_and(|t| !t.kind.is_data());
        if part == Part::Data && audio {
            return Err((ILLEGAL_REQUEST, 0x64));
        }
        self.stop_audio(NO_AUDIO);
        let near = lba == self.next;
        self.next = lba;
        self.left = count;
        self.part = part;
        self.data.clear();
        self.lba = lba;
        Ok(Execution::Wait(SECTOR_NS + if near { 0 } else { SEEK_NS }))
    }

    // ------------------------------------------------------------------
    // Commands
    // ------------------------------------------------------------------

    pub(crate) fn execute(&mut self, packet: &[u8]) -> Execution {
        let mut p = [0; PACKET_SIZE];
        p.copy_from_slice(&packet[..PACKET_SIZE]);
        // INQUIRY and REQUEST SENSE work in every state
        if !matches!(p[0], 0x03 | 0x12) {
            if let Some(code) = self.attention.take() {
                self.sense = (UNIT_ATTENTION, code);
                return Execution::Failed(UNIT_ATTENTION);
            }
        }
        let result = if self.tray_ns > 0 {
            let disc = self.disc.take();
            let result = self.command(&p);
            self.disc = disc;
            result
        } else {
            self.command(&p)
        };
        match result {
            Ok(result) => {
                if p[0] != 0x03 {
                    self.sense = (0, 0);
                }
                result
            }
            Err(sense) => {
                self.sense = sense;
                Execution::Failed(sense.0)
            }
        }
    }

    fn command(&mut self, p: &[u8; PACKET_SIZE]) -> Result<Execution, Sense> {
        let word = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]) as usize;
        let dword = |i: usize| u32::from_be_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
        let msf = |i: usize| Msf::new(p[i], p[i + 1], p[i + 2]).to_lba();
        let ready = || match self.disc {
            Some(_) => Ok(()),
            None => Err((NOT_READY, 0x3A)),
        };
        match p[0] {
            // TEST UNIT READY
            0x00 => ready().map(|_| Execution::Done),
            // REQUEST SENSE
            0x03 => {
                if self.sense.0 == 0 {
                    if let Some(code) = self.attention.take() {
                        self.sense = (UNIT_ATTENTION, code);
                    }
                }
                let mut data = vec![0; 18];
                data[0] = 0x70;
                data[2] = self.sense.0;
                data[7] = 10;
                data[12] = self.sense.1;
                self.sense = (0, 0);
                self.answer(data, p[4] as usize)
            }
            // INQUIRY
            0x12 => {
                let mut data = vec![0x05, 0x80, 0x00, 0x21, 31, 0, 0, 0];
                data.extend(b"HEMU    CD-ROM          1.0 ");
                self.answer(data, p[4] as usize)
            }
            // START STOP UNIT: the disc stays in
            0x1B => {
                if p[4] & 1 == 0 {
                    self.stop_audio(NO_AUDIO);
                }
                Ok(Execution::Done)
            }
            // PREVENT ALLOW MEDIUM REMOVAL, SET CD SPEED
            0x1E | 0xBB => Ok(Execution::Done),
            // READ CAPACITY
            0x25 => {
                ready()?;
                let last = self.disc.as_ref().map_or(0, |d| d.leadout() - 1);
                let mut data = last.to_be_bytes().to_vec();
                data.extend(2048u32.to_be_bytes());
                self.answer(data, 8)
            }
            // READ (10), READ (12)
            0x28 => self.read_sectors(dword(2), word(7) as u32, Part::Data),
            0xA8 => self.read_sectors(dword(2), dword(6), Part::Data),
            // SEEK
            0x2B => {
                ready()?;
                self.stop_audio(NO_AUDIO);
                self.lba = dword(2);
                Ok(Execution::Done)
            }
            // READ CD, READ CD MSF
            0xBE => {
                let count = dword(5) & 0xFF_FFFF;
                self.read_cd(p, dword(2), count)
            }
            0xB9 => {
                let (start, end) = (msf(3), msf(6));
                self.read_cd(p, start, end.saturating_sub(start))
            }
            0x42 => {
                ready()?;
                let data = self.sub_channel(p);
                self.answer(data, word(7))
            }
            0x43 => {
                ready()?;
                let data = self.table_of_contents(p)?;
                self.answer(data, word(7))
            }
            // READ HEADER
            0x44 => {
                ready()?;
                let lba = dword(2);
                let mut data = vec![1, 0, 0, 0];
                data.extend(address(lba, p[1] & 2 != 0));
                self.answer(data, word(7))
            }
            // PLAY AUDIO (10), (12), MSF and TRACK INDEX
            0x45 | 0xA5 => {
                let count = if p[0] == 0x45 {
                    word(7) as u32
                } else {
                    dword(6)
                };
                let start = match dword(2) {
                    u32::MAX => self.lba,
                    lba => lba,
                };
                self.play(start, start.saturating_add(count))
            }
            0x47 => {
                let start = if p[3..6] == [0xFF; 3] {
                    self.lba
                } else {
                    msf(3)
                };
                self.play(start, msf(6))
            }
            0x48 => {
                let disc = self.disc.as_ref().ok_or((NOT_READY, 0x3A))?;
                let start = disc.track(p[4]).ok_or((ILLEGAL_REQUEST, 0x24))?.start;
                let end = disc.track(p[7]).map_or(disc.leadout(), |t| t.end);
                self.play(start, end)
            }
            // PAUSE RESUME
            0x4B => {
                self.audio_status = match (p[8] & 1, self.audio_status) {
                    (0, PLAYING | PAUSED) => PAUSED,
                    (1, PLAYING | PAUSED) => PLAYING,
                    _ => return Err((ILLEGAL_REQUEST, 0x2C)),
                };
                Ok(Execution::Done)
            }
            // STOP PLAY
            0x4E => {
                self.stop_audio(NO_AUDIO);
                Ok(Execution::Done)
            }
            // MODE SENSE (6), (10)
            0x1A | 0x5A => {
                let data = self.mode_pages(p[2] & 0x3F, p[2] >> 6, p[0] == 0x5A)?;
                let size = if p[0] == 0x5A { word(7) } else { p[4] as usize };
                self.answer(data, size)
            }
            // MODE SELECT (6), (10)
            0x15 | 0x55 => {
                let size = if p[0] == 0x55 { word(7) } else { p[4] as usize };
                self.mode_header = if p[0] == 0x55 { 8 } else { 4 };
                Ok(if size == 0 {
                    Execution::Done
                } else {
                    Execution::Receive(size)
                })
            }
            // MECHANISM STATUS
            0xBD => {
                let state = if self.is_playing() { 0x20 } else { 0 };
                self.answer(vec![0, state, 0, 0, 0, 0, 0, 0], word(8))
            }
            // Invalid command
            _ => Err((ILLEGAL_REQUEST, 0x20)),
        }
    }

    fn read_cd(&mut self, p: &[u8; PACKET_SIZE], lba: u32, count: u32) -> Result<Execution, Sense> {
        let disc = self.disc.as_ref().ok_or((NOT_READY, 0x3A))?;
        let audio = disc.track_at(lba).is_some_and(|t| !t.kind.is_data());
        let part = match (p[9] & 0xF8, audio) {
            (0, _) => return Ok(Execution::Done),
            (_, true) | (0xF8, _) => Part::Raw(0, 2352),
            (0x10, _) => Part::Data,
            // User data with EDC and ECC; header and everything after it
            (0x18, _) => Part::Raw(16, 2336),
            (0x78, _) => Part::Raw(12, 2340),
            _ => return Err((ILLEGAL_REQUEST, 0x24)),
        };
        self.read_sectors(lba, count, part)
    }

    fn sub_channel(&self, p: &[u8; PACKET_SIZE]) -> Vec<u8> {
        let mut data = vec![0, self.audio_status, 0, 0];
        if p[2] & 0x40 == 0 {
            return data;
        }
        let msf = p[1] & 2 != 0;
        data.push(p[3]);
        match p[3] {
            1 => {
                if let Some(disc) = &self.disc {
                    let q = disc.subq(self.lba);
                    data.extend([0x10 | q.control, q.track, q.index]);
                    data.extend(address(self.lba, msf));
                    let relative = q.relative.to_sectors();
                    data.extend(if msf {
                        [0, q.relative.minute, q.relative.second, q.relative.frame]
                    } else {
                        relative.to_be_bytes()
                    });
                }
            }
            // No catalogue number or ISRC
            _ => data.extend([0; 19]),
        }
        data[3] = data.len() as u8 - 4;
        data
    }

    fn table_of_contents(&self, p: &[u8; PACKET_SIZE]) -> Result<Vec<u8>, Sense> {
        let disc = self.disc.as_ref().ok_or((NOT_READY, 0x3A))?;
        let msf = p[1] & 2 != 0;
        let format = match p[2] & 7 {
            0 => p[9] >> 6,
            n => n,
        };
        let control = |data: bool| if data { 0x14 } else { 0x10 };
        let (first, last) = (disc.first_track(), disc.last_track());
        let mut data = vec![0, 0, first, last];
        match format {
            0 => {
                if p[6] > last && p[6] != 0xAA {
                    return Err((ILLEGAL_REQUEST, 0x24));
                }
                for track in disc.tracks().iter().filter(|t| t.number >= p[6]) {
                    data.extend([0, control(track.kind.is_data()), track.number, 0]);
                    data.extend(address(track.start, msf));
                }
                let is_data = disc.tracks().last().is_some_and(|t| t.kind.is_data());
                data.extend([0, control(is_data), 0xAA, 0]);
                data.extend(address(disc.leadout(), msf));
            }
            // First track of the last session
            1 => {
                [data[2], data[3]] = [1, 1];
                let track = &disc.tracks()[0];
                data.extend([0, control(track.kind.is_data()), first, 0]);
                data.extend(address(track.start, msf));
            }
            // The table as it is on the disc
            2 => {
                [data[2], data[3]] = [1, 1];
                let mut entry = |control: u8, point: u8, [m, s, f]: [u8; 3]| {
                    data.extend([1, control, 0, point, 0, 0, 0, 0, m, s, f]);
                };
                let is_data = |n: u8| disc.track(n).is_some_and(|t| t.kind.is_data());
                let time = |lba: u32| {
                    let t = Msf::from_lba(lba);
                    [t.minute, t.second, t.frame]
                };
                entry(control(is_data(first)), 0xA0, [first, 0, 0]);
                entry(control(is_data(last)), 0xA1, [last, 0, 0]);
                entry(control(is_data(last)), 0xA2, time(disc.leadout()));
                for track in disc.tracks() {
                    entry(
                        control(track.kind.is_data()),
                        track.number,
                        time(track.start),
                    );
                }
            }
            _ => return Err((ILLEGAL_REQUEST, 0x24)),
        }
        let size = (data.len() as u16 - 2).to_be_bytes();
        data[..2].copy_from_slice(&size);
        Ok(data)
    }

    fn mode_pages(&self, page: u8, control: u8, long: bool) -> Result<Vec<u8>, Sense> {
        // Page control 1 asks which values can be changed, 3 for saved ones
        if control == 3 {
            return Err((ILLEGAL_REQUEST, 0x39));
        }
        let changeable = control == 1;
        let mut data = vec![0; if long { 8 } else { 4 }];
        // Medium type: door closed with a data disc, or no disc
        data[if long { 2 } else { 1 }] = match &self.disc {
            Some(disc) if disc.tracks().iter().all(|t| !t.kind.is_data()) => 0x02,
            Some(disc) if disc.tracks().iter().any(|t| !t.kind.is_data()) => 0x03,
            Some(_) => 0x01,
            None => 0x70,
        };
        let mut found = false;
        let mut add = |code: u8, content: &[u8]| {
            if page == code || page == 0x3F {
                found = true;
                data.extend([code, content.len() as u8]);
                if changeable && code != 0x0E {
                    data.extend(vec![0; content.len()]);
                } else {
                    data.extend(content);
                }
            }
        };
        // Error recovery, CD-ROM, audio control, capabilities
        add(0x01, &[0, 0, 0, 0, 0, 0]);
        add(0x0D, &[0, 0, 0, 60, 0, 75]);
        let [left, right] = if changeable { [0xFF; 2] } else { self.volume };
        let fixed = if changeable { 0 } else { 1 };
        add(
            0x0E,
            &[
                fixed * 4,
                0,
                0,
                0,
                0,
                fixed * 75,
                fixed,
                left,
                fixed * 2,
                right,
                0,
                0,
                0,
                0,
            ],
        );
        let speed = (24u16 * 176).to_be_bytes();
        add(
            0x2A,
            &[
                0, 0, // reads CD-ROM only
                0x71, 0x03, 0x29, 0x03, speed[0], speed[1], 0x01, 0x00, 0x00, 0x80, speed[0],
                speed[1], 0, 0, 0, 0,
            ],
        );
        if !found {
            return Err((ILLEGAL_REQUEST, 0x24));
        }
        if long {
            let size = (data.len() as u16 - 2).to_be_bytes();
            data[..2].copy_from_slice(&size);
        } else {
            data[0] = data.len() as u8 - 1;
        }
        Ok(data)
    }

    /// The data of MODE SELECT: only the volume is of interest
    pub(crate) fn receive(&mut self, data: &[u8]) -> Execution {
        let mut rest = data.get(self.mode_header..).unwrap_or(&[]);
        while let [code, size, ..] = *rest {
            let end = 2 + size as usize;
            if code & 0x3F == 0x0E && rest.len() >= 12 {
                self.volume = [rest[9], rest[11]];
            }
            rest = rest.get(end..).unwrap_or(&[]);
        }
        Execution::Done
    }
}

/// A position as a sector number or as minute, second and frame
fn address(lba: u32, msf: bool) -> [u8; 4] {
    if msf {
        let t = Msf::from_lba(lba);
        [0, t.minute, t.second, t.frame]
    } else {
        lba.to_be_bytes()
    }
}

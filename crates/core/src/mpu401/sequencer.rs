//! The intelligent mode: eight tracks and the conductor, the clock and the
//! commands for them

use super::{message, Outputs};

/// Versions that programs ask for: 1.5, revision A
const VERSION: u8 = 0x15;
const REVISION: u8 = 0x01;

const TRACKS: usize = 8;
/// Its place after the tracks
const CONDUCTOR: usize = TRACKS;
/// The conductor comes first: its tempo is for the notes at the same time.
const ORDER: [usize; TRACKS + 1] = [CONDUCTOR, 0, 1, 2, 3, 4, 5, 6, 7];

/// Clocks that a time can have, which is also what a time without an event stands for
const LONGEST: u8 = 240;
/// Marks in the data of a track, in place of an event
const MARK_MEASURE_END: u8 = 0xF9;
const MARK_DATA_END: u8 = 0xFC;

/// MIDI clocks in a beat
const MIDI_CLOCKS: u32 = 24;

/// Bytes that the computer has not read. With more, those are left out that
/// would only tell of time passing.
const WAITING: usize = 32;

/// System messages on the cable
const EXCLUSIVE: u8 = 0xF0;
const EXCLUSIVE_END: u8 = 0xF7;
const CLOCK: u8 = 0xF8;
const START: u8 = 0xFA;
const CONTINUE: u8 = 0xFB;
const STOP: u8 = 0xFC;

/// Nanoseconds in a minute, times the relative tempo of 1/1
const MINUTE: u64 = 60_000_000_000 * 64;

/// What a track does when its time has come
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Event {
    Nothing,
    Midi(Channel),
    /// A command of the conductor with its value
    Set(u8, u8),
    End,
}

/// A message for a MIDI channel
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Channel {
    status: u8,
    data: [u8; 2],
}

impl Channel {
    /// How many bytes come after the status
    fn data_length(status: u8) -> usize {
        if matches!(status >> 4, 0xC | 0xD) {
            1
        } else {
            2
        }
    }

    /// Read a message, which can leave out a status that is the same as the last one.
    /// `None` if it is not complete.
    fn parse(bytes: &[u8], last_status: u8) -> Option<Self> {
        let (status, data) = match bytes {
            [status @ 0x80..=0xFF, data @ ..] => (*status, data),
            data => (last_status, data),
        };
        let length = Self::data_length(status);
        let first = *data.first()?;
        let second = if length == 2 { *data.get(1)? } else { 0 };
        Some(Self {
            status,
            data: [first & 0x7F, second & 0x7F],
        })
    }
}

/// One of the tracks, or the conductor
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Track {
    /// It has come to its end.
    ended: bool,
    /// Clocks until the event. Below 0 if the computer is late with it: then
    /// the next one is not late too.
    wait: i16,
    event: Option<Event>,
    /// The status that data without one belongs to
    status: u8,
}

/// What the next byte of data is
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Expect {
    /// The answer to a request, if there is one
    #[default]
    Answer,
    /// The value of a command
    Value(u8),
    /// A message that is sent at once, with the status of this track
    Message(u8),
    /// A system message
    System,
    /// The rest of a system message with this many bytes
    SystemData(u8),
    /// A system exclusive message up to its end
    Exclusive,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Sequencer {
    /// Beats per minute
    tempo: u8,
    /// Factor for the tempo in 1/64
    relative_tempo: u8,
    /// Internal clocks per beat
    timebase: u8,
    /// Whether the clock runs by itself. The others that can be chosen are
    /// not connected.
    internal_clock: bool,
    /// Time of the clock, in units of which [`MINUTE`] are one
    phase: u64,
    /// MIDI clocks in a beat of the metronome, and its beats in a measure
    metronome: u8,
    beats: u8,

    /// Quarters of internal clocks between two messages to the computer
    host_clock: u8,
    host_clock_on: bool,
    host_clock_time: u16,

    /// A bit for each track that plays
    active: u8,
    conductor_on: bool,
    playing: bool,
    tracks: [Track; TRACKS + 1],
    /// The track that the computer has been asked to give an event for
    asked: Option<u8>,
    /// Bytes that it has to read until it knows of that
    unread: usize,
    expect: Expect,
    /// The bytes so far of an answer, and of a message to send at once
    answer: Vec<u8>,
    message: Vec<u8>,

    /// Internal clocks since the last MIDI clock on the cable
    midi_clock_time: u8,
    /// Send the clock, start and stop on the cable
    real_time: bool,
    /// Notes that are on, by channel
    notes: [[u64; 2]; 16],
    /// Turn them off when the tracks stop
    notes_off: bool,

    recording: bool,
    /// Clocks since the last byte of the recording, and in this measure
    record_time: u8,
    measure_time: u32,
    measure_end_on: bool,
}

impl Default for Sequencer {
    fn default() -> Self {
        Self {
            tempo: 100,
            relative_tempo: 0x40,
            timebase: 120,
            internal_clock: true,
            phase: 0,
            metronome: 12,
            beats: 8,
            host_clock: 240,
            host_clock_on: false,
            host_clock_time: 0,
            active: 0,
            conductor_on: false,
            playing: false,
            tracks: Default::default(),
            asked: None,
            unread: 0,
            expect: Expect::Answer,
            answer: Vec::new(),
            message: Vec::new(),
            midi_clock_time: 0,
            real_time: true,
            notes: [[0; 2]; 16],
            notes_off: true,
            recording: false,
            record_time: 0,
            measure_time: 0,
            measure_end_on: true,
        }
    }
}

impl Sequencer {
    pub fn reset(&mut self, out: &mut Outputs) {
        self.end_message(out);
        self.silence(out);
        *self = Self::default();
    }

    /// A command, which has been acknowledged
    pub fn command(&mut self, v: u8, out: &mut Outputs) {
        self.end_message(out);
        match v {
            0x00..=0x2F => self.start_and_stop(v, out),
            0x30 => self.notes_off = false,
            0x32 => self.real_time = false,
            0x80 => self.internal_clock = true,
            // A tape, or the clock on the MIDI input
            0x81 | 0x82 => self.internal_clock = false,
            0x8C | 0x8D => self.measure_end_on = v & 1 != 0,
            0x8E | 0x8F => self.conductor_on = v & 1 != 0,
            0x94 | 0x95 => {
                self.host_clock_on = v & 1 != 0;
                self.host_clock_time = 0;
            }
            0xA0..=0xA7 => {
                let wait = self.tracks[(v & 7) as usize].wait;
                out.host.push_back(wait.clamp(0, LONGEST as i16) as u8);
            }
            0xAB => out.host.push_back(std::mem::take(&mut self.record_time)),
            0xAC => out.host.push_back(VERSION),
            0xAD => out.host.push_back(REVISION),
            0xAF => out.host.push_back(self.tempo),
            0xB1 => self.relative_tempo = 0x40,
            0xB8 => self.rewind(out),
            0xB9 => self.silence(out),
            0xBA => self.record_time = 0,
            // 48 to 192
            0xC2..=0xC8 => self.timebase = (v & 0xF) * 24,
            0xD0..=0xD7 => self.expect = Expect::Message(v & 7),
            0xDF => self.expect = Expect::System,
            0xE0..=0xE2 | 0xE4 | 0xE6 | 0xE7 | 0xEC..=0xEF => self.expect = Expect::Value(v),
            // Settings of what is not there: the metronome, the MIDI input, a tape
            _ => {}
        }
        self.run(out);
    }

    /// A byte at the data port
    pub fn data(&mut self, v: u8, out: &mut Outputs) {
        match self.expect {
            Expect::Answer => self.take_answer(v),
            Expect::Value(command) => {
                self.expect = Expect::Answer;
                self.set(command, v);
            }
            Expect::Message(track) => self.take_message(track, v, out),
            Expect::System => self.system(v, out),
            Expect::SystemData(left) => {
                (out.midi)(v);
                self.expect = match left {
                    0 | 1 => Expect::Answer,
                    left => Expect::SystemData(left - 1),
                };
            }
            Expect::Exclusive => {
                let is_end = (0x80..CLOCK).contains(&v);
                (out.midi)(if is_end { EXCLUSIVE_END } else { v });
                if is_end {
                    self.expect = Expect::Answer;
                }
            }
        }
        self.run(out);
    }

    /// The computer has read one of the bytes for it
    pub fn byte_was_read(&mut self) {
        self.unread = self.unread.saturating_sub(1);
    }

    pub fn advance(&mut self, ns: u64, out: &mut Outputs) {
        if !self.internal_clock {
            return;
        }
        let rate = self.tempo as u64 * self.relative_tempo as u64 * self.timebase as u64;
        self.phase = self.phase.saturating_add(ns.saturating_mul(rate));
        while self.phase >= MINUTE {
            self.phase -= MINUTE;
            self.clock(out);
        }
    }

    /// One internal clock
    fn clock(&mut self, out: &mut Outputs) {
        if self.playing {
            for i in 0..self.tracks.len() {
                if self.is_running(i) {
                    let track = &mut self.tracks[i];
                    track.wait = (track.wait - 1).max(-(LONGEST as i16));
                }
            }
            self.midi_clock_time += 1;
            if self.midi_clock_time >= self.timebase / MIDI_CLOCKS as u8 {
                self.midi_clock_time = 0;
                self.send_real_time(CLOCK, out);
            }
        }
        if self.recording {
            self.record_clock(out);
        }
        if self.host_clock_on {
            let period = match self.host_clock {
                0 => 256,
                v => v as u16,
            };
            self.host_clock_time += 4;
            if self.host_clock_time >= period {
                self.host_clock_time %= period;
                if out.host.len() < WAITING {
                    out.host.push_back(message::CLOCK_TO_HOST);
                }
            }
        }
        self.run(out);
    }

    /// The recording of an input with nothing connected has only times.
    fn record_clock(&mut self, out: &mut Outputs) {
        let has_space = out.host.len() < WAITING;
        self.record_time += 1;
        if self.record_time >= LONGEST {
            self.record_time = 0;
            if has_space {
                out.host.push_back(message::TIMING_OVERFLOW);
            }
        }
        let midi_clocks = self.metronome as u32 * self.beats as u32;
        let measure = midi_clocks * self.timebase as u32 / MIDI_CLOCKS;
        self.measure_time += 1;
        if self.measure_time >= measure.max(1) {
            self.measure_time = 0;
            if self.measure_end_on && has_space {
                let time = std::mem::take(&mut self.record_time);
                out.host.extend([time, MARK_MEASURE_END]);
            }
        }
    }

    /// The commands 00h to 2Fh have two bits each for the cable, the tracks and
    /// the recording. 0Ah starts the tracks, 0Bh goes on and 05h stops them.
    fn start_and_stop(&mut self, v: u8, out: &mut Outputs) {
        const STOPS: u8 = 1;
        const STARTS: u8 = 2;
        const CONTINUES: u8 = 3;
        match v & 3 {
            STOPS => self.send_real_time(STOP, out),
            STARTS => self.send_real_time(START, out),
            CONTINUES => self.send_real_time(CONTINUE, out),
            _ => {}
        }
        match v >> 2 & 3 {
            STOPS => {
                self.playing = false;
                self.withdraw_request(out);
                self.silence(out);
            }
            STARTS => {
                // With a start on the cable too, it is from the beginning.
                if v & 3 == STARTS {
                    self.rewind(out);
                    self.midi_clock_time = 0;
                }
                self.playing = true;
            }
            _ => {}
        }
        match v >> 4 {
            STOPS if self.recording => {
                self.recording = false;
                let time = std::mem::take(&mut self.record_time);
                out.host.extend([time, MARK_DATA_END]);
            }
            // Alone it only waits for the command that starts.
            STARTS if v & 0xF != 0 => {
                self.recording = true;
                self.record_time = 0;
                self.measure_time = 0;
            }
            _ => {}
        }
    }

    /// Set a value, for the computer or the conductor
    fn set(&mut self, command: u8, v: u8) {
        match command {
            0xE0 => self.tempo = v,
            0xE1 => self.relative_tempo = v,
            // TODO: E2h (graduation) lets E1h change the tempo little by little
            0xE4 => self.metronome = v,
            0xE6 => self.beats = v,
            0xE7 => self.host_clock = v,
            0xEC => self.active = v,
            _ => {}
        }
    }

    /// Whether a track plays, or the conductor
    fn is_running(&self, track: usize) -> bool {
        let is_on = match track {
            CONDUCTOR => self.conductor_on,
            track => self.active >> track & 1 != 0,
        };
        is_on && !self.tracks[track].ended
    }

    /// All tracks start again with the next event.
    fn rewind(&mut self, out: &mut Outputs) {
        self.tracks = Default::default();
        self.withdraw_request(out);
    }

    /// Forget the request that has no answer yet. The track asks again when it
    /// plays.
    fn withdraw_request(&mut self, out: &mut Outputs) {
        if self.asked.take().is_some() && self.unread > 0 {
            out.host.remove(self.unread - 1);
        }
        self.unread = 0;
        self.answer.clear();
    }

    /// Do what is due, and ask for what comes after it
    fn run(&mut self, out: &mut Outputs) {
        // A message on the cable is not interrupted.
        if !self.playing || !matches!(self.expect, Expect::Answer | Expect::Value(_)) {
            return;
        }
        for i in ORDER {
            if self.is_running(i) && self.tracks[i].wait <= 0 {
                if let Some(event) = self.tracks[i].event.take() {
                    self.perform(i, event, out);
                }
            }
        }
        if self.active != 0 && (0..TRACKS).all(|i| !self.is_running(i)) {
            self.playing = false;
            self.withdraw_request(out);
            out.host.push_back(message::ALL_END);
            return;
        }
        if let Some(asked) = self.asked {
            if self.is_running(asked as usize) {
                return;
            }
            // It was turned off.
            self.withdraw_request(out);
        }
        // The latest first, so that none has to wait for the others
        let without = ORDER
            .into_iter()
            .filter(|&i| self.is_running(i) && self.tracks[i].event.is_none());
        if let Some(track) = without.min_by_key(|&i| self.tracks[i].wait) {
            out.host.push_back(match track {
                CONDUCTOR => message::CONDUCTOR_REQUEST,
                track => message::TRACK_REQUEST + track as u8,
            });
            self.asked = Some(track as u8);
            self.unread = out.host.len();
        }
    }

    fn perform(&mut self, track: usize, event: Event, out: &mut Outputs) {
        match event {
            Event::Nothing => {}
            Event::Midi(message) => self.send(message, out),
            Event::Set(command, v) => self.set(command, v),
            Event::End => self.tracks[track].ended = true,
        }
    }

    /// A byte of the event that was asked for
    fn take_answer(&mut self, v: u8) {
        let Some(asked) = self.asked else {
            return;
        };
        self.answer.push(v);
        let track = &mut self.tracks[asked as usize];
        let Some((time, event)) = parse(&self.answer, asked as usize, track.status) else {
            return;
        };
        if let Event::Midi(message) = event {
            track.status = message.status;
        }
        track.wait = track.wait.saturating_add(time as i16);
        track.event = Some(event);
        self.asked = None;
        self.unread = 0;
        self.answer.clear();
    }

    /// A byte of a message that is sent at once
    fn take_message(&mut self, track: u8, v: u8, out: &mut Outputs) {
        if self.message.is_empty() && v >= EXCLUSIVE {
            return self.system(v, out);
        }
        self.message.push(v);
        let last = &mut self.tracks[track as usize].status;
        // Data without any status is nothing.
        let is_lost = v < 0x80 && self.message.len() == 1 && *last == 0;
        let message = Channel::parse(&self.message, *last).filter(|_| !is_lost);
        if let Some(message) = message {
            *last = message.status;
            self.send(message, out);
        }
        if message.is_some() || is_lost {
            self.message.clear();
            self.expect = Expect::Answer;
        }
    }

    /// The first byte of a system message
    fn system(&mut self, v: u8, out: &mut Outputs) {
        self.expect = match v {
            EXCLUSIVE => Expect::Exclusive,
            // Song position and song number
            0xF2 => Expect::SystemData(2),
            0xF3 => Expect::SystemData(1),
            _ => Expect::Answer,
        };
        if v >= EXCLUSIVE {
            (out.midi)(v);
        }
    }

    /// A command in the middle of a message ends it.
    fn end_message(&mut self, out: &mut Outputs) {
        match std::mem::take(&mut self.expect) {
            Expect::Exclusive => (out.midi)(EXCLUSIVE_END),
            Expect::Message(_) => self.message.clear(),
            _ => {}
        }
    }

    fn send(&mut self, message: Channel, out: &mut Outputs) {
        let Channel { status, data } = message;
        let length = Channel::data_length(status);
        (out.midi)(status);
        data[..length].iter().for_each(|&v| (out.midi)(v));
        let [key, velocity] = data;
        let notes = &mut self.notes[(status & 0xF) as usize][(key >> 6) as usize];
        let bit = 1 << (key & 0x3F);
        match status >> 4 {
            0x9 if velocity > 0 => *notes |= bit,
            0x8 | 0x9 => *notes &= !bit,
            _ => {}
        }
    }

    fn send_real_time(&mut self, v: u8, out: &mut Outputs) {
        if self.real_time {
            (out.midi)(v);
        }
    }

    /// Turn off the notes that are on
    fn silence(&mut self, out: &mut Outputs) {
        let notes = std::mem::take(&mut self.notes);
        if !self.notes_off {
            return;
        }
        for (channel, notes) in (0..).zip(notes) {
            for key in (0..128).filter(|key| notes[key >> 6] >> (key & 0x3F) & 1 != 0) {
                for v in [0x80 | channel, key as u8, 0x40] {
                    (out.midi)(v);
                }
            }
        }
    }

    pub fn is_valid(&self) -> bool {
        let is_track = |track: u8| usize::from(track) < self.tracks.len();
        let expects_track = match self.expect {
            Expect::Message(track) => is_track(track),
            _ => true,
        };
        let is_sound = |track: &Track| track.wait.unsigned_abs() <= 2 * LONGEST as u16;
        expects_track
            && self.asked.is_none_or(is_track)
            && self.timebase <= 192
            && self.record_time < LONGEST
            && self.host_clock_time < 256
            && self.phase < MINUTE
            && self.tracks.iter().all(is_sound)
    }
}

/// The time and the event of an answer, or `None` if it is not complete
fn parse(bytes: &[u8], track: usize, last_status: u8) -> Option<(u8, Event)> {
    let (time, rest) = match bytes {
        // A time without an event
        [message::TIMING_OVERFLOW, ..] => return Some((LONGEST, Event::Nothing)),
        // A mark without a time
        [LONGEST..=0xFF, ..] => (0, bytes),
        [time, rest @ ..] => (*time, rest),
        [] => return None,
    };
    let event = match *rest {
        [] => return None,
        [MARK_DATA_END, ..] => Event::End,
        // Also the end of a measure, which is only for the metronome
        [EXCLUSIVE..=0xFF, ..] => Event::Nothing,
        [command @ 0xE0..=0xE7, ..] if track == CONDUCTOR => Event::Set(command, *rest.get(1)?),
        _ if track == CONDUCTOR => Event::Nothing,
        [0..=0x7F, ..] if last_status == 0 => Event::Nothing,
        _ => Event::Midi(Channel::parse(rest, last_status)?),
    };
    Some((time, event))
}

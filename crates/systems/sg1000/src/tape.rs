//! Cassette recorder connected to the SC-3000
//!
//! The computer cannot start or stop the recorder, the user presses its buttons.
//! Here the recorder follows the program instead: the tape runs while the program
//! listens to it, and records while the program writes.

use emu_core::cassette::{Cassette, CassetteError};
use serde::{Deserialize, Serialize};

const CYCLES_PER_US: f64 = 3.579545;
/// The keyboard is on the same port as the tape. A program that polls the port
/// more often than this without a long pause is loading, not scanning keys.
const LISTENING_READS: u32 = 64;
/// Longest pause in the polling while a program is loading (about 5 ms)
const LISTENING_GAP: u64 = 18_000;
/// A recording ends after this time without a level change (about 1.5 s)
const RECORDING_GAP: u64 = 5_400_000;
/// Fewer level changes than this are not a recording
const MIN_RECORDING: usize = 256;

/// Cassette recorder
#[derive(Debug, Default)]
pub struct Recorder {
    tape: Option<Cassette>,
    /// The tape was loaded from a file that recordings can be saved in
    writable: bool,
    last_read: u64,
    reads: u32,
    /// Times between the changes of the output level, in cycles
    recording: Vec<u64>,
    output: bool,
    last_change: u64,
    /// WAV file to save
    modified: Option<Vec<u8>>,
}

/// Save state. The tape itself stays in the recorder, like other media.
#[derive(Serialize, Deserialize)]
struct State {
    position: Option<(usize, f64)>,
    last_read: u64,
    reads: u32,
    recording: Vec<u64>,
    output: bool,
    last_change: u64,
}

impl Recorder {
    /// Insert a tape. Recordings are saved as WAV, so a tape from another kind of
    /// file is write-protected.
    pub fn insert(&mut self, data: &[u8]) -> Result<(), CassetteError> {
        let tape = Cassette::load(data)?;
        self.writable = data.is_empty() || data.starts_with(b"RIFF");
        self.tape = Some(tape);
        self.recording.clear();
        self.modified = None;
        Ok(())
    }

    pub fn eject(&mut self) {
        self.tape = None;
        self.recording.clear();
        self.modified = None;
    }

    pub fn is_loaded(&self) -> bool {
        self.tape.is_some()
    }

    /// Forget the timing, as the cycle counter starts over. The tape stays where it is.
    pub fn reset(&mut self) {
        self.finish_recording();
        self.last_read = 0;
        self.reads = 0;
        self.output = false;
        self.last_change = 0;
    }

    /// The program reads the signal from the tape
    pub fn read(&mut self, now: u64) -> bool {
        let elapsed = now.saturating_sub(self.last_read);
        self.last_read = now;
        self.reads = if elapsed > LISTENING_GAP {
            0
        } else {
            self.reads.saturating_add(1)
        };
        let Some(tape) = &mut self.tape else {
            return false;
        };
        if self.reads > LISTENING_READS {
            tape.advance(elapsed as f64 / CYCLES_PER_US);
        }
        tape.level()
    }

    /// The program sets the signal to the tape
    pub fn write(&mut self, level: bool, now: u64) {
        if level == self.output {
            return;
        }
        self.output = level;
        if self.tape.is_some() && self.writable {
            let elapsed = now.saturating_sub(self.last_change);
            self.recording.push(elapsed);
        }
        self.last_change = now;
    }

    /// Call regularly: stores a recording once the program has finished it
    pub fn update(&mut self, now: u64) {
        if !self.recording.is_empty() && now.saturating_sub(self.last_change) > RECORDING_GAP {
            self.finish_recording();
        }
    }

    fn finish_recording(&mut self) {
        let recording = std::mem::take(&mut self.recording);
        let Some(tape) = &mut self.tape else {
            return;
        };
        if recording.len() < MIN_RECORDING {
            return;
        }
        // Round the times of the changes, not of the pulses, to avoid drift. The
        // first pulse is the time before the recording.
        let mut time = 0;
        let mut time_us = 0;
        let mut pulses = vec![500_000];
        for pulse in &recording[1..] {
            time += pulse;
            let end_us = (time as f64 / CYCLES_PER_US).round() as u64;
            pulses.push((end_us - time_us) as u32);
            time_us = end_us;
        }
        pulses.push(500_000);
        tape.append(&pulses);
        self.modified = Some(tape.to_wav());
    }

    /// Contents of the tape if something was recorded since it was last saved
    pub fn modified(&self) -> Option<&[u8]> {
        self.modified.as_deref()
    }

    pub fn mark_saved(&mut self) {
        self.modified = None;
    }

    pub fn state(&self) -> serde_json::Value {
        serde_json::to_value(State {
            position: self.tape.as_ref().map(Cassette::position),
            last_read: self.last_read,
            reads: self.reads,
            recording: self.recording.clone(),
            output: self.output,
            last_change: self.last_change,
        })
        .unwrap_or_default()
    }

    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        let state = State::deserialize(state)?;
        if let (Some(tape), Some(position)) = (&mut self.tape, state.position) {
            tape.set_position(position);
        }
        self.last_read = state.last_read;
        self.reads = state.reads;
        self.recording = state.recording;
        self.output = state.output;
        self.last_change = state.last_change;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tape_runs_only_while_the_program_listens() {
        let mut recorder = Recorder::default();
        recorder.insert(b"0000000000").unwrap();
        // Keyboard scan: 8 reads per frame
        let mut now = 0;
        for _ in 0..1000 {
            for _ in 0..8 {
                now += 100;
                assert!(!recorder.read(now));
            }
            now += 59_000;
        }
        // Loading: 1200 Hz means a level change every 1491 cycles
        let mut changes = 0;
        let mut level = false;
        for _ in 0..(1491 * 10 / 50 + LISTENING_READS) {
            now += 50;
            let new = recorder.read(now);
            changes += (new != level) as u32;
            level = new;
        }
        assert_eq!(changes, 10);
    }

    #[test]
    fn recording_is_stored_and_can_be_played() {
        let mut recorder = Recorder::default();
        recorder.insert(b"").unwrap();
        let mut now = 1_000_000;
        for i in 0..600 {
            now += 1491;
            recorder.write(i % 2 == 0, now);
        }
        recorder.update(now + 1000);
        assert!(recorder.modified().is_none(), "still recording");
        recorder.update(now + RECORDING_GAP + 1);
        let wav = recorder.modified().unwrap().to_vec();
        recorder.mark_saved();
        assert!(recorder.modified().is_none());

        let mut player = Recorder::default();
        player.insert(&wav).unwrap();
        let (mut level, mut last, mut good) = (false, 0, 0);
        for now in (0..60_000_000).step_by(50) {
            let new = player.read(now);
            if new != level {
                good += (now - last).abs_diff(1491).le(&150) as u32;
                (level, last) = (new, now);
            }
        }
        // The tape starts over, so everything is heard several times
        assert!(good >= 598, "{good}");
    }

    #[test]
    fn write_protection_and_short_noise() {
        let mut recorder = Recorder::default();
        recorder.insert(b"01").unwrap();
        for i in 0..600 {
            recorder.write(i % 2 == 0, i * 1491);
        }
        recorder.reset();
        assert!(
            recorder.modified().is_none(),
            "a .bit file is not overwritten"
        );

        recorder.insert(b"").unwrap();
        for i in 0..20 {
            recorder.write(i % 2 == 0, i * 1491);
        }
        recorder.reset();
        assert!(recorder.modified().is_none(), "too short");
        assert!(recorder.insert(b"?").is_err());
    }
}

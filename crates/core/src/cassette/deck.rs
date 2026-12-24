//! Cassette recorder: a tape and what the computer records on it
//!
//! What moves the tape differs between computers (a motor line, buttons, or a
//! person), so that is up to the system. It passes the level of its output and the
//! time in clock cycles.

use super::{Cassette, CassetteError};
use serde::{Deserialize, Serialize};

/// Fewer level changes than this are not a recording
const MIN_RECORDING: usize = 256;
/// Silence before and after a recording
const SILENCE_US: u32 = 500_000;

/// A recorder. Save states have the recording in progress but not the tape, which
/// stays in the recorder like other media.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TapeDeck {
    #[serde(skip)]
    tape: Option<Cassette>,
    /// File to save after a recording
    #[serde(skip)]
    modified: Option<Vec<u8>>,

    output: bool,
    /// Time of the last change of the output
    last_change: u64,
    /// Times between the changes of the output level, in cycles
    recording: Vec<u64>,
    /// Level after the first change of the recording
    #[serde(default)]
    first_level: bool,
}

impl TapeDeck {
    /// Insert a tape. An empty file is a blank tape.
    pub fn insert(&mut self, data: &[u8]) -> Result<(), CassetteError> {
        self.tape = Some(Cassette::load(data)?);
        self.modified = None;
        self.recording.clear();
        Ok(())
    }

    pub fn eject(&mut self) {
        self.tape = None;
        self.modified = None;
        self.recording.clear();
    }

    pub fn tape(&self) -> Option<&Cassette> {
        self.tape.as_ref()
    }

    pub fn tape_mut(&mut self) -> Option<&mut Cassette> {
        self.tape.as_mut()
    }

    pub fn has_tape(&self) -> bool {
        self.tape.is_some()
    }

    /// Put the tape of another recorder into this one
    pub fn take_tape(&mut self, old: &mut Self) {
        self.tape = old.tape.take();
        self.modified = old.modified.take();
    }

    /// Set the signal to the tape. It is recorded if `records`.
    pub fn write(&mut self, level: bool, now: u64, records: bool) {
        if level == self.output {
            return;
        }
        self.output = level;
        if records && self.tape.as_ref().is_some_and(Cassette::is_writable) {
            if self.recording.is_empty() {
                self.first_level = level;
            }
            self.recording.push(now.saturating_sub(self.last_change));
        }
        self.last_change = now;
    }

    /// Cycles since the last change, while there is a recording
    pub fn recording_pause(&self, now: u64) -> Option<u64> {
        let is_recording = !self.recording.is_empty();
        is_recording.then(|| now.saturating_sub(self.last_change))
    }

    /// The system starts over, and counts its cycles from 0. The tape stays where it
    /// is.
    pub fn reset(&mut self) {
        self.output = false;
        self.last_change = 0;
        self.recording.clear();
        self.first_level = false;
    }

    /// Put a recording at the end of the tape. `rising` is the level of the output
    /// that gives a high level on the tape, `cycle_us` the length of a cycle in µs.
    pub fn finish_recording(&mut self, cycle_us: f64, rising: bool) {
        let recording = std::mem::take(&mut self.recording);
        let Some(tape) = &mut self.tape else {
            return;
        };
        if recording.len() < MIN_RECORDING {
            return;
        }
        // The first pulse was the time before the recording
        let mut pulses = vec![SILENCE_US];
        if self.first_level != rising {
            pulses.push(SILENCE_US / 1000);
        }
        // Round the times of the changes, not of the pulses, to avoid drift
        let (mut time, mut time_us) = (0, 0);
        for pulse in &recording[1..] {
            time += pulse;
            let end_us = (time as f64 * cycle_us).round() as u64;
            pulses.push((end_us - time_us) as u32);
            time_us = end_us;
        }
        pulses.push(SILENCE_US);
        tape.append(&pulses);
        self.modified = Some(tape.to_file());
    }

    /// Contents of the tape if something was recorded since it was last saved
    pub fn modified(&self) -> Option<&[u8]> {
        self.modified.as_deref()
    }

    pub fn mark_saved(&mut self) {
        self.modified = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::cas;
    use super::*;

    fn record(deck: &mut TapeDeck, pulses: &[u32]) {
        let mut now = 1000;
        for (at, &pulse) in pulses.iter().enumerate() {
            now += pulse as u64 * 2;
            deck.write(at % 2 == 0, now, true);
        }
        assert_eq!(deck.recording_pause(now + 7), Some(7));
        deck.finish_recording(0.5, true);
        assert_eq!(deck.recording_pause(now), None);
    }

    #[test]
    fn a_recording_keeps_the_kind_of_file() {
        let mut data = cas::SIGNATURE.to_vec();
        data.extend([0xD3; 16]);
        let signal = cas::pulses(&data);
        let mut deck = TapeDeck::default();
        deck.insert(&data).unwrap();
        record(&mut deck, &signal);
        assert_eq!(deck.modified(), Some(&[&data[..], &data[..]].concat()[..]));
        deck.mark_saved();
        assert!(deck.modified().is_none());

        deck.insert(b"").unwrap();
        record(&mut deck, &signal);
        assert!(deck.modified().unwrap().starts_with(b"RIFF"));
    }

    #[test]
    fn some_files_are_write_protected() {
        let mut deck = TapeDeck::default();
        deck.insert(b"01").unwrap();
        for now in 0..1000 {
            deck.write(now % 2 == 0, now, true);
        }
        assert_eq!(deck.recording_pause(1000), None);
    }
}

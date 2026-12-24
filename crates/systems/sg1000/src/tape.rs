//! Cassette recorder connected to the SC-3000
//!
//! The computer cannot start or stop the recorder, the user presses its buttons.
//! Here the recorder follows the program instead: the tape runs while the program
//! listens to it, and records while the program writes.

use emu_core::cassette::{Cassette, CassetteError, TapeDeck};
use serde::{Deserialize, Serialize};

const CYCLES_PER_US: f64 = 3.579545;
/// The keyboard is on the same port as the tape. A program that polls the port
/// more often than this without a long pause is loading, not scanning keys.
const LISTENING_READS: u32 = 64;
/// Longest pause in the polling while a program is loading (about 5 ms)
const LISTENING_GAP: u64 = 18_000;
/// A recording ends after this time without a level change (about 1.5 s)
const RECORDING_GAP: u64 = 5_400_000;

/// Cassette recorder
#[derive(Debug, Default)]
pub struct Recorder {
    deck: TapeDeck,
    last_read: u64,
    reads: u32,
}

/// Save state. The tape itself stays in the recorder, like other media.
#[derive(Serialize, Deserialize)]
struct State {
    position: Option<(usize, f64)>,
    last_read: u64,
    reads: u32,
    #[serde(flatten)]
    deck: TapeDeck,
}

impl Recorder {
    /// Insert a tape. An empty file is a blank tape.
    pub fn insert(&mut self, data: &[u8]) -> Result<(), CassetteError> {
        self.deck.insert(data)
    }

    pub fn eject(&mut self) {
        self.deck.eject();
    }

    pub fn is_loaded(&self) -> bool {
        self.deck.has_tape()
    }

    /// Forget the timing, as the cycle counter starts over. The tape stays where it is.
    pub fn reset(&mut self) {
        self.finish_recording();
        self.last_read = 0;
        self.reads = 0;
        self.deck.reset();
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
        let Some(tape) = self.deck.tape_mut() else {
            return false;
        };
        if self.reads > LISTENING_READS {
            tape.advance(elapsed as f64 / CYCLES_PER_US);
        }
        tape.level()
    }

    /// The program sets the signal to the tape
    pub fn write(&mut self, level: bool, now: u64) {
        self.deck.write(level, now, true);
    }

    /// Call regularly: stores a recording once the program has finished it
    pub fn update(&mut self, now: u64) {
        let pause = self.deck.recording_pause(now);
        if pause.is_some_and(|cycles| cycles > RECORDING_GAP) {
            self.finish_recording();
        }
    }

    fn finish_recording(&mut self) {
        self.deck.finish_recording(1.0 / CYCLES_PER_US, true);
    }

    /// Contents of the tape if something was recorded since it was last saved
    pub fn modified(&self) -> Option<&[u8]> {
        self.deck.modified()
    }

    pub fn mark_saved(&mut self) {
        self.deck.mark_saved();
    }

    pub fn state(&self) -> serde_json::Value {
        serde_json::to_value(State {
            position: self.deck.tape().map(Cassette::position),
            last_read: self.last_read,
            reads: self.reads,
            deck: self.deck.clone(),
        })
        .unwrap_or_default()
    }

    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        let mut state = State::deserialize(state)?;
        state.deck.take_tape(&mut self.deck);
        self.deck = state.deck;
        if let (Some(tape), Some(position)) = (self.deck.tape_mut(), state.position) {
            tape.set_position(position);
        }
        self.last_read = state.last_read;
        self.reads = state.reads;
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

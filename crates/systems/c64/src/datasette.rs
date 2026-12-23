//! Datasette: the cassette recorder on the processor port
//!
//! The computer switches the motor and sees whether a button is down, but
//! somebody has to press it. Here PLAY goes down by itself when a program
//! waits for that, and stays down until the tape is changed or the machine is
//! reset. A program that writes gets a new recording at the end of the tape.

use emu_core::cassette::{Cassette, CassetteError};
use serde::{Deserialize, Serialize};

/// A program that looks at the button this many times, with no longer pauses
/// than this many cycles, is waiting for it.
const WAITING_READS: u32 = 200;
const WAITING_GAP: u64 = 1000;
/// Fewer level changes than this are not a recording.
const MIN_RECORDING: usize = 256;

/// Cassette recorder
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Datasette {
    #[serde(skip)]
    tape: Option<Cassette>,
    /// The file is a TAP file rather than a WAV recording
    #[serde(skip)]
    is_tap: bool,
    /// File to save after a recording
    #[serde(skip)]
    modified: Option<Vec<u8>>,

    /// For save states, which leave out the tape
    position: (usize, f64),
    button: bool,
    motor: bool,
    /// The tape moves
    running: bool,
    level: bool,
    /// Length of a clock cycle in µs
    cycle_us: f64,

    reads: u32,
    last_read: u64,

    output: bool,
    last_change: u64,
    /// Times between the changes of the output level, in cycles, and the level
    /// after the first change
    recording: Vec<u64>,
    first_level: bool,
}

impl Datasette {
    pub fn new(clock: u32) -> Self {
        Self {
            cycle_us: 1_000_000.0 / clock as f64,
            ..Self::default()
        }
    }

    /// Insert a tape. An empty file is a blank tape.
    pub fn insert(&mut self, data: &[u8]) -> Result<(), CassetteError> {
        self.tape = Some(Cassette::load(data)?);
        self.is_tap = !data.is_empty() && !data.starts_with(b"RIFF");
        self.modified = None;
        self.recording.clear();
        self.release();
        Ok(())
    }

    pub fn eject(&mut self) {
        self.tape = None;
        self.modified = None;
        self.recording.clear();
        self.release();
    }

    pub fn has_tape(&self) -> bool {
        self.tape.is_some()
    }

    pub fn has_program(&self) -> bool {
        self.tape.as_ref().is_some_and(|t| !t.is_blank())
    }

    /// Put the tape of another recorder into this one, at the position that
    /// this one remembers.
    pub fn take_tape(&mut self, old: &mut Self) {
        self.tape = old.tape.take();
        self.is_tap = old.is_tap;
        self.modified = old.modified.take();
        if let Some(tape) = &mut self.tape {
            tape.set_position(self.position);
        }
    }

    fn release(&mut self) {
        self.button = false;
        self.reads = 0;
        self.update();
    }

    /// Reset of the machine: the tape is rewound.
    pub fn reset(&mut self) {
        self.finish_recording();
        self.motor = false;
        self.release();
        if let Some(tape) = &mut self.tape {
            tape.rewind();
            self.position = tape.position();
        }
        self.last_read = 0;
        self.last_change = 0;
    }

    fn update(&mut self) {
        self.running = self.motor && self.button && self.tape.is_some();
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// The program looks at the button. Returns whether one is down.
    pub fn read_button(&mut self, now: u64) -> bool {
        if now.saturating_sub(self.last_read) > WAITING_GAP {
            self.reads = 0;
        }
        self.last_read = now;
        self.reads += 1;
        if self.reads > WAITING_READS && self.tape.is_some() && !self.motor {
            self.button = true;
            self.update();
        }
        self.button
    }

    pub fn is_button_down(&self) -> bool {
        self.button
    }

    /// Lines from the computer
    pub fn set_lines(&mut self, motor: bool, output: bool, now: u64) {
        if output != self.output {
            self.output = output;
            if self.running {
                if self.recording.is_empty() {
                    self.first_level = output;
                }
                self.recording.push(now.saturating_sub(self.last_change));
            }
            self.last_change = now;
        }
        if motor != self.motor {
            self.motor = motor;
            self.update();
            if !motor {
                self.finish_recording();
            }
        }
    }

    /// One clock cycle while the tape moves. Returns whether there was a
    /// falling edge.
    #[inline]
    pub fn tick(&mut self) -> bool {
        let Some(tape) = &mut self.tape else {
            return false;
        };
        tape.advance(self.cycle_us);
        self.position = tape.position();
        let level = tape.level();
        let fallen = self.level && !level;
        self.level = level;
        fallen
    }

    fn finish_recording(&mut self) {
        let recording = std::mem::take(&mut self.recording);
        let Some(tape) = &mut self.tape else {
            return;
        };
        if recording.len() < MIN_RECORDING {
            return;
        }
        // Round the times of the changes, not of the pulses, to avoid drift
        let (mut time, mut time_us) = (0, 0);
        let mut pulses = vec![500_000];
        // The recorder inverts the signal: a rising output falls on the tape
        if self.first_level {
            pulses.push(500);
        }
        for pulse in &recording[1..] {
            time += pulse;
            let end_us = (time as f64 * self.cycle_us).round() as u64;
            pulses.push((end_us - time_us) as u32);
            time_us = end_us;
        }
        pulses.push(500_000);
        tape.append(&pulses);
        self.modified = Some(if self.is_tap {
            tape.to_tap()
        } else {
            tape.to_wav()
        });
    }

    /// Contents of the tape if something was recorded since it was last saved
    pub fn modified(&self) -> Option<&[u8]> {
        self.modified.as_deref()
    }

    pub fn mark_saved(&mut self) {
        self.modified = None;
    }
}

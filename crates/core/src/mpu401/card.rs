//! A card with the interface and a synthesizer at the other end of the cable

use super::Mpu401;
use crate::midi::{self, SoundFont, Synth};
use std::collections::VecDeque;
use std::sync::Arc;

/// Stereo frames per second of the output
pub const OUTPUT_RATE: u32 = midi::SAMPLE_RATE;

/// Frames that wait for the host at most
const QUEUE: usize = OUTPUT_RATE as usize / 4;

const SECOND: u64 = 1_000_000_000;

/// The card. It has no sound of its own: that comes from what is connected.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MidiCard {
    mpu: Mpu401,
    synth: Option<Box<Synth>>,
    /// Nanoseconds times [`OUTPUT_RATE`] since the last output frame
    time: u64,
    queue: VecDeque<[i16; 2]>,
}

impl Default for MidiCard {
    fn default() -> Self {
        Self::new()
    }
}

/// What a byte on the cable does
fn cable(synth: &mut Option<Box<Synth>>) -> impl FnMut(u8) + '_ {
    move |v| {
        if let Some(synth) = synth {
            synth.write(v);
        }
    }
}

impl MidiCard {
    pub fn new() -> Self {
        Self {
            mpu: Mpu401::new(),
            synth: None,
            time: 0,
            queue: VecDeque::new(),
        }
    }

    /// Connect a synthesizer to the cable
    pub fn connect_synth(&mut self, synth: Synth) {
        self.synth = Some(Box::new(synth));
    }

    /// Give the synthesizer of a card from a save state its bank, which is not
    /// saved
    pub fn restore_synth(&mut self, font: Arc<SoundFont>) {
        if let Some(synth) = &mut self.synth {
            synth.restore(font);
        }
    }

    /// Whether a card from a save state can be used
    pub fn is_valid(&self) -> bool {
        self.mpu.is_valid() && self.time < SECOND
    }

    /// Read the data (0) or the status (1) port
    pub fn read(&mut self, offset: u8) -> u8 {
        self.mpu.read(offset)
    }

    /// Write the data (0) or the command (1) port
    pub fn write(&mut self, offset: u8, v: u8) {
        self.mpu.write(offset, v, &mut cable(&mut self.synth));
    }

    /// The interrupt line
    pub fn irq(&self) -> bool {
        self.mpu.irq()
    }

    /// Let time pass
    pub fn advance(&mut self, mut ns: u64) {
        const RATE: u64 = OUTPUT_RATE as u64;
        while ns > 0 {
            // Up to the next frame, so that each event is heard in its own
            let step = (SECOND - self.time).div_ceil(RATE).min(ns);
            ns -= step;
            self.mpu.advance(step, &mut cable(&mut self.synth));
            self.time += step * RATE;
            if self.time < SECOND {
                return;
            }
            self.time -= SECOND;
            let frame = self.synth.as_mut().map_or([0.0; 2], |synth| synth.sample());
            if self.queue.len() == QUEUE {
                self.queue.pop_front();
            }
            self.queue.push_back(frame.map(|v| (v * 32_768.0) as i16));
        }
    }

    /// The next frame at [`OUTPUT_RATE`], if there is one
    pub fn output(&mut self) -> [i16; 2] {
        self.queue.pop_front().unwrap_or_default()
    }

    /// Drop the oldest frames that wait for [`output`](Self::output) if there
    /// are more than `count`, which would only be a delay
    pub fn limit_waiting(&mut self, count: usize) {
        let excess = self.queue.len().saturating_sub(count);
        self.queue.drain(..excess);
    }
}

//! Audio output stream shared by all systems.
//!
//! The emulation thread pushes interleaved stereo samples once per emulated
//! frame ([`AudioQueue::push`]); the audio device pulls them through
//! [`AudioStream`]. Between the two sits a small buffer with a target fill
//! level ([`TARGET_LATENCY`]) and a time-stretcher (WSOLA: waveform
//! similarity overlap-add) whose tempo follows the rate at which samples
//! arrive:
//!
//! - At full speed the tempo is exactly 1 and the input is passed through
//!   unchanged. Small corrections (clock drift between the wall clock and
//!   the audio device, bursty frame delivery) only kick in once the buffer
//!   is clearly off its target.
//! - When the emulation runs slower than real time (a host that cannot keep
//!   up) the audio is stretched to fill the gaps: it plays slower but at the
//!   right pitch and without dropouts, instead of being chopped into short
//!   pieces separated by silence.
//! - Fast-forward compresses the audio the same way.
//! - When samples stop arriving (pause, menu) the stream fades out, and it
//!   fades back in once the buffer has refilled.

use crate::rom_detect::SystemType;
use rodio::Source;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

pub use emu_frontend::session::SAMPLE_RATE;

/// Buffer fill the stream steers towards, in stereo frames (~120 ms).
pub const TARGET_LATENCY: usize = SAMPLE_RATE as usize * 120 / 1000;

/// Frames buffered beyond this (~0.5 s, e.g. after a stall) are dropped.
const MAX_BUFFERED: usize = SAMPLE_RATE as usize / 2;

/// WSOLA window length in frames (~23 ms) and its synthesis hop.
const WINDOW: usize = 1024;
const HOP: usize = WINDOW / 2;

/// Search range for the best-matching segment, in frames (~3 ms).
const SEARCH: usize = 128;

/// Tempo range.
const MIN_TEMPO: f64 = 0.25;
const MAX_TEMPO: f64 = 4.0;

/// Deviations from tempo 1 smaller than this are ignored, so full-speed
/// audio is passed through bit-exactly.
const DEADBAND: f64 = 0.02;

/// How strongly the buffer level error corrects the tempo, above and
/// below the target.
const LEVEL_GAIN: f64 = 0.05;
const LOW_GAIN: f64 = 0.5;

/// Fill deviations from the target (as a fraction of it) that are left
/// alone, below and above.
const LOW_BAND: f64 = 0.25;
const HIGH_BAND: f64 = 0.5;

/// Gain that makes a system about as loud as the others.
///
/// The target is an integrated loudness (ITU-R BS.1770) of -18 LUFS for a typical
/// game, which is where systems that play recorded music at full scale end up by
/// themselves. The gains come from the median of several games for each system.
/// They are a little lower where the target would clip the loudest game measured.
pub fn system_gain(system: SystemType) -> f32 {
    match system {
        SystemType::NES | SystemType::Chip8 => 3.0,
        SystemType::MegaDrive => 2.2,
        SystemType::MSX | SystemType::MSX2 => 2.0,
        // All with an SN76489
        SystemType::SMS
        | SystemType::GameGear
        | SystemType::SG1000
        | SystemType::SC3000
        | SystemType::ColecoVision => 1.1,
        SystemType::Atari5200 | SystemType::Atari800 | SystemType::GameAndWatch => 1.2,
        // For the games that were sold. Free homebrew is often much quieter
        SystemType::GBA => 1.2,
        SystemType::Atari2600 => 0.8,
        SystemType::GameBoy => 0.7,
        // The software decides how much of the full range it uses
        SystemType::PC
        | SystemType::SNES
        | SystemType::N64
        | SystemType::PS1
        | SystemType::Saturn => 1.0,
        // Many games use the full range all the time
        SystemType::NDS => 0.7,
        SystemType::Atari7800 | SystemType::C64 => 1.0,
        // Many games are quieter, but the loudest ones have no room for more
        SystemType::PcEngine | SystemType::Starling => 1.4,
    }
}

/// Shared state between producer and consumer.
struct Shared {
    /// Interleaved stereo samples not yet taken by the stream, from -1 to 1.
    samples: VecDeque<f32>,
    /// Stereo frames pushed in total.
    pushed: u64,
    /// What the output is multiplied with.
    gain: f32,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            samples: VecDeque::new(),
            pushed: 0,
            gain: 1.0,
        }
    }
}

/// Producer side, owned by the emulation loop. Cheap to clone.
#[derive(Clone, Default)]
pub struct AudioQueue {
    shared: Arc<Mutex<Shared>>,
}

impl AudioQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the volume in percent. The ear hears loudness roughly as a power of
    /// the amplitude, so half of the scale is a quarter of the amplitude.
    pub fn set_volume(&self, percent: u8) {
        let volume = percent.min(100) as f32 / 100.0;
        self.shared.lock().unwrap().gain = volume * volume;
    }

    /// Push interleaved stereo samples, multiplied with `gain`.
    pub fn push(&self, samples: &[i16], gain: f32) {
        let mut s = self.shared.lock().unwrap();
        let scale = gain / 32768.0;
        let scaled = samples
            .iter()
            .map(|&sample| (f32::from(sample) * scale).clamp(-1.0, 1.0));
        s.samples.extend(scaled);
        s.pushed += (samples.len() / 2) as u64;
        let max = MAX_BUFFERED * 2;
        if s.samples.len() > max {
            let excess = (s.samples.len() - max) & !1;
            s.samples.drain(..excess);
        }
    }

    /// Push `samples` as returned by a system for `frames` stereo frames:
    /// interleaved stereo when the length matches, otherwise mono
    /// (duplicated to both channels, padded with silence). `gain` is the
    /// [`system_gain`].
    pub fn push_frame_samples(&self, samples: &[i16], frames: usize, gain: f32) {
        if samples.len() == frames * 2 {
            self.push(samples, gain);
        } else {
            let stereo: Vec<i16> = (0..frames)
                .flat_map(|i| {
                    let s = samples.get(i).copied().unwrap_or(0);
                    [s, s]
                })
                .collect();
            self.push(&stereo, gain);
        }
    }

    /// The consumer for this queue.
    pub fn stream(&self) -> AudioStream {
        AudioStream::new(self.shared.clone())
    }
}

/// Consumer side: a rodio source producing interleaved stereo `f32`.
pub struct AudioStream {
    shared: Arc<Mutex<Shared>>,
    /// Input frames taken from the queue; `input[0]` has index `base`.
    input: VecDeque<[f32; 2]>,
    base: u64,
    /// Natural continuation of the previous segment (absolute index).
    nat: u64,
    /// Nominal (unaligned) start of the next segment; advances by
    /// `HOP * tempo` per step.
    pos: f64,
    /// Second half of the previous segment, already windowed.
    tail: Vec<[f32; 2]>,
    /// Output of the last step, interleaved, read by `next`.
    out: Vec<f32>,
    out_pos: usize,
    /// The last step was an exact continuation of the one before.
    continuous: bool,
    /// Waiting for the buffer to fill before (re)starting.
    filling: bool,
    /// Estimated input rate relative to real time (two smoothing stages).
    rate: [f64; 2],
    last_pushed: Option<u64>,
    /// Input frames and steps counted while filling.
    fill_frames: u64,
    fill_steps: u64,
    window: Vec<f32>,
    /// Gain at the end of the last step, and what it is on its way to.
    gain: f32,
    target_gain: f32,
}

impl AudioStream {
    fn new(shared: Arc<Mutex<Shared>>) -> Self {
        let gain = shared.lock().unwrap().gain;
        // Periodic Hann: two windows overlapping by half sum to exactly 1.
        let window = (0..WINDOW)
            .map(|i| {
                let x = std::f64::consts::PI * i as f64 / WINDOW as f64;
                (x.sin() * x.sin()) as f32
            })
            .collect();
        Self {
            shared,
            input: VecDeque::new(),
            base: 0,
            nat: 0,
            pos: 0.0,
            tail: vec![[0.0; 2]; HOP],
            out: Vec::with_capacity(HOP * 2),
            out_pos: 0,
            continuous: false,
            filling: true,
            rate: [1.0; 2],
            last_pushed: None,
            fill_frames: 0,
            fill_steps: 0,
            window,
            gain,
            target_gain: gain,
        }
    }

    /// Move everything queued into `input`; returns frames pushed since the
    /// last call.
    fn take_input(&mut self) -> u64 {
        let mut s = self.shared.lock().unwrap();
        let pushed = s.pushed;
        self.target_gain = s.gain;
        let n = s.samples.len() & !1;
        let mut it = s.samples.drain(..n);
        while let (Some(l), Some(r)) = (it.next(), it.next()) {
            self.input.push_back([l, r]);
        }
        drop(it);
        drop(s);
        let new = pushed - self.last_pushed.unwrap_or(pushed);
        self.last_pushed = Some(pushed);
        new
    }

    /// Multiply the output of a step with the gain. A new gain is reached
    /// gradually, because a jump would be heard as a click.
    fn apply_gain(&mut self) {
        if self.gain == 1.0 && self.target_gain == 1.0 {
            return;
        }
        let frames = self.out.len() / 2;
        let change = (self.target_gain - self.gain) / frames.max(1) as f32;
        for (i, frame) in self.out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let gain = self.gain + change * (i + 1) as f32;
            frame.iter_mut().for_each(|sample| *sample *= gain);
        }
        self.gain = self.target_gain;
    }

    fn end(&self) -> u64 {
        self.base + self.input.len() as u64
    }

    fn frame(&self, idx: u64) -> [f32; 2] {
        self.input[(idx - self.base) as usize]
    }

    /// Restart at the oldest buffered frame, fading in from silence.
    fn restart(&mut self) {
        self.continuous = false;
        self.nat = self.base;
        self.pos = self.base as f64;
        self.tail.iter_mut().for_each(|f| *f = [0.0; 2]);
        self.filling = false;
    }

    /// Output silence (after fading out what is left) until the buffer has
    /// refilled.
    fn underrun(&mut self) {
        self.continuous = false;
        self.out.clear();
        for f in &self.tail {
            self.out.extend_from_slice(f);
        }
        self.tail.iter_mut().for_each(|f| *f = [0.0; 2]);
        self.filling = true;
    }

    /// Current tempo: input frames consumed per output frame.
    fn tempo(&self, level: f64) -> f64 {
        let target = TARGET_LATENCY as f64;
        // Fill error outside a band around the target (the normal ripple of
        // frames arriving in bursts), scaled so an empty buffer gives -1.
        let raw = ((level - target) / target).clamp(-1.0, 3.0);
        let err = if raw < 0.0 {
            (raw + LOW_BAND).min(0.0) / (1.0 - LOW_BAND)
        } else {
            (raw - HIGH_BAND).max(0.0)
        };
        // Slow down firmly as the buffer runs low (it may have to last
        // until the next burst of frames), speed up gently when it is full.
        let gain = if err < 0.0 { LOW_GAIN } else { LEVEL_GAIN };
        let tempo = (self.rate[1] * (1.0 + gain * err)).clamp(MIN_TEMPO, MAX_TEMPO);
        if (tempo - 1.0).abs() < DEADBAND {
            1.0
        } else {
            tempo
        }
    }

    /// Produce the next `HOP` output frames into `out`.
    fn step(&mut self) {
        let new = self.take_input();

        if self.filling {
            // Measure the input rate from the first frames that arrive.
            if new > 0 || self.fill_steps > 0 {
                self.fill_frames += new;
                self.fill_steps += 1;
            }
            if self.end() - self.base >= TARGET_LATENCY as u64 {
                // A burst can fill the buffer at once; start at no more than
                // real time and let the estimate catch up.
                let est = self.fill_frames as f64 / (self.fill_steps * HOP as u64) as f64;
                let est = est.clamp(MIN_TEMPO, 1.0);
                self.rate = [est; 2];
                self.fill_frames = 0;
                self.fill_steps = 0;
                self.restart();
            } else {
                self.out.clear();
                self.out.resize(HOP * 2, 0.0);
                // Keep only what a restart needs.
                let keep = self.end().saturating_sub(TARGET_LATENCY as u64);
                self.drop_before(keep);
                return;
            }
        }

        // Input rate relative to real time: two cascaded ~0.5 s averages,
        // smoothing out frames that arrive in bursts.
        let alpha = HOP as f64 / (SAMPLE_RATE as f64 * 0.5);
        self.rate[0] += alpha * (new as f64 / HOP as f64 - self.rate[0]);
        self.rate[1] += alpha * (self.rate[0] - self.rate[1]);

        let level = (self.end() as f64 - self.pos).max(0.0);
        let tempo = self.tempo(level);
        let start = if tempo == 1.0 {
            // Exact continuation: the output equals the input.
            self.pos = self.nat as f64;
            self.nat
        } else {
            match self.best_match(self.pos.round() as u64) {
                Some(s) => s,
                None => return self.underrun(),
            }
        };
        if start + WINDOW as u64 > self.end() {
            return self.underrun();
        }

        self.out.clear();
        // Two exact continuations in a row: overlap-adding would give the
        // input back (up to rounding), so copy it.
        let copy = tempo == 1.0 && self.continuous;
        for i in 0..HOP {
            let x = self.frame(start + i as u64);
            if copy {
                self.out.extend_from_slice(&x);
            } else {
                let w = self.window[i];
                let t = self.tail[i];
                self.out.push(t[0] + x[0] * w);
                self.out.push(t[1] + x[1] * w);
            }
        }
        self.continuous = tempo == 1.0;
        for i in 0..HOP {
            let x = self.frame(start + (HOP + i) as u64);
            let w = self.window[HOP + i];
            self.tail[i] = [x[0] * w, x[1] * w];
        }
        self.nat = start + HOP as u64;
        self.pos += HOP as f64 * tempo;
        let keep = self
            .nat
            .min((self.pos as u64).saturating_sub(SEARCH as u64));
        self.drop_before(keep);
    }

    /// Segment start near `nominal` whose first half best continues the
    /// previous segment (input from `nat` on); `None` if the input does not
    /// reach far enough.
    fn best_match(&self, nominal: u64) -> Option<u64> {
        let natural = self.nat;
        let lo = nominal.saturating_sub(SEARCH as u64).max(self.base);
        let hi = nominal + SEARCH as u64;
        if hi + WINDOW as u64 > self.end() || natural + HOP as u64 > self.end() {
            return None;
        }
        let mono = |idx: u64| {
            let f = self.frame(idx);
            f[0] + f[1]
        };
        let mut best = nominal;
        let mut best_score = f32::MIN;
        let mut cand = lo;
        while cand <= hi {
            let (mut dot, mut energy) = (0.0f32, 1e-9f32);
            for i in (0..HOP as u64).step_by(4) {
                let a = mono(natural + i);
                let b = mono(cand + i);
                dot += a * b;
                energy += b * b;
            }
            let score = dot / energy.sqrt();
            if score > best_score {
                best_score = score;
                best = cand;
            }
            cand += 2;
        }
        Some(best)
    }

    fn drop_before(&mut self, keep_from: u64) {
        while self.base < keep_from && !self.input.is_empty() {
            self.input.pop_front();
            self.base += 1;
        }
    }
}

impl Iterator for AudioStream {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.out_pos >= self.out.len() {
            self.step();
            self.apply_gain();
            self.out_pos = 0;
        }
        let s = self.out[self.out_pos];
        self.out_pos += 1;
        Some(s)
    }
}

impl Source for AudioStream {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> std::num::NonZero<u16> {
        std::num::NonZero::new(2).unwrap()
    }

    fn sample_rate(&self) -> std::num::NonZero<u32> {
        std::num::NonZero::new(SAMPLE_RATE).unwrap()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 735; // stereo frames per 60 Hz frame

    fn sine(freq: f64, from: usize, n: usize) -> Vec<i16> {
        (from..from + n)
            .flat_map(|i| {
                let v = (i as f64 * freq * std::f64::consts::TAU / SAMPLE_RATE as f64).sin();
                let s = (v * 12000.0) as i16;
                [s, s / 2]
            })
            .collect()
    }

    #[test]
    fn volume_changes_without_a_click() {
        let q = AudioQueue::new();
        let mut stream = q.stream();
        let mut play = |frames: usize| {
            (0..frames)
                .map(|_| {
                    q.push(&[16384; 2 * FRAME], 1.0);
                    let out: Vec<f32> = stream.by_ref().take(2 * FRAME).collect();
                    out
                })
                .collect::<Vec<_>>()
                .concat()
        };
        assert_eq!(play(60).last(), Some(&0.5));
        q.set_volume(50);
        let out = play(10);
        assert!(out.windows(3).all(|s| (s[2] - s[0]).abs() < 0.002));
        assert_eq!(out.last(), Some(&0.125));
        q.set_volume(0);
        assert_eq!(play(10).last(), Some(&0.0));
        q.set_volume(100);
        assert_eq!(play(10).last(), Some(&0.5));
    }

    /// Run `seconds` of real time, pushing `per_frame` input frames per
    /// 60 Hz frame; returns the left channel of the output.
    fn run(per_frame: usize, seconds: usize, input: impl Fn(usize, usize) -> Vec<i16>) -> Vec<f32> {
        let q = AudioQueue::new();
        let mut stream = q.stream();
        let mut out = Vec::new();
        let mut pushed = 0;
        for _ in 0..seconds * 60 {
            q.push(&input(pushed, per_frame), 1.0);
            pushed += per_frame;
            for _ in 0..FRAME {
                out.push(stream.next().unwrap());
                stream.next().unwrap();
            }
        }
        out
    }

    #[test]
    fn full_speed_is_passed_through_unchanged() {
        let out = run(FRAME, 3, |from, n| sine(441.0, from, n));
        let input: Vec<f32> = sine(441.0, 0, 3 * 60 * FRAME)
            .chunks(2)
            .map(|c| c[0] as f32 / 32768.0)
            .collect();
        // The stream starts (with a fade-in) once TARGET_LATENCY frames are
        // buffered, at a step boundary.
        let lead = out.iter().position(|&s| s != 0.0).unwrap() / HOP * HOP;
        for i in lead + HOP..out.len() {
            assert_eq!(out[i], input[i - lead], "frame {i}");
        }
    }

    fn zero_crossings(s: &[f32]) -> usize {
        s.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
    }

    #[test]
    fn slow_emulation_is_stretched_without_gaps_or_pitch_change() {
        // Emulation at half speed: half the samples arrive.
        let out = run(FRAME / 2, 6, |from, n| sine(441.0, from, n));
        let last = &out[out.len() - SAMPLE_RATE as usize * 2..];
        // No dropouts: never more than a few silent frames in a row.
        let mut run_len = 0;
        for &s in last {
            run_len = if s.abs() < 1e-4 { run_len + 1 } else { 0 };
            assert!(run_len < 8, "dropout in stretched audio");
        }
        // Same pitch: 441 Hz keeps 441 crossings per second.
        let crossings = zero_crossings(last) as f64 / 2.0;
        assert!((crossings - 441.0).abs() < 441.0 * 0.02, "{crossings} Hz");
    }

    #[test]
    fn bursty_delivery_plays_without_dropouts() {
        // A slow GUI loop delivers 4 frames' worth every 4th frame (~67 ms).
        let q = AudioQueue::new();
        let mut stream = q.stream();
        let mut out = Vec::new();
        let mut pushed = 0;
        for frame in 0..6 * 60 {
            if frame % 4 == 3 {
                q.push(&sine(441.0, pushed, FRAME * 4), 1.0);
                pushed += FRAME * 4;
            }
            for _ in 0..FRAME {
                out.push(stream.next().unwrap());
                stream.next().unwrap();
            }
        }
        let last = &out[out.len() - SAMPLE_RATE as usize * 3..];
        let mut run_len = 0;
        for &s in last {
            run_len = if s.abs() < 1e-4 { run_len + 1 } else { 0 };
            assert!(run_len < 8, "dropout");
        }
        let crossings = zero_crossings(last) as f64 / 3.0;
        assert!((crossings - 441.0).abs() < 441.0 * 0.02, "{crossings} Hz");
    }

    #[test]
    fn fast_forward_is_compressed() {
        let out = run(FRAME * 2, 6, |from, n| sine(441.0, from, n));
        let last = &out[out.len() - SAMPLE_RATE as usize * 2..];
        let crossings = zero_crossings(last) as f64 / 2.0;
        assert!((crossings - 441.0).abs() < 441.0 * 0.02, "{crossings} Hz");
    }

    #[test]
    fn stops_cleanly_and_restarts() {
        let q = AudioQueue::new();
        let mut stream = q.stream();
        let mut pushed = 0;
        let mut out = Vec::new();
        for frame in 0..360 {
            // Input pauses between 2 s and 4 s.
            if !(120..240).contains(&frame) {
                q.push(&sine(441.0, pushed, FRAME), 1.0);
                pushed += FRAME;
            }
            for _ in 0..FRAME * 2 {
                out.push(stream.next().unwrap());
            }
        }
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        // Silent during the pause, playing again at the end.
        let pause = &out[3 * SAMPLE_RATE as usize * 2..(3 * SAMPLE_RATE as usize + 4410) * 2];
        assert!(pause.iter().all(|&s| s == 0.0));
        let end = &out[out.len() - 4410 * 2..];
        assert!(end.iter().any(|&s| s.abs() > 0.1));
    }

    #[test]
    fn mono_samples_are_duplicated() {
        let q = AudioQueue::new();
        q.push_frame_samples(&[1024, 2048, 4096], 4, 1.0);
        let s = q.shared.lock().unwrap();
        let expected = [1.0, 1.0, 2.0, 2.0, 4.0, 4.0, 0.0, 0.0].map(|sample| sample / 32.0);
        assert_eq!(s.samples, expected);
        assert_eq!(s.pushed, 4);
    }

    #[test]
    fn samples_get_the_gain_of_the_system_and_stay_in_range() {
        let q = AudioQueue::new();
        q.push(&[4096, -8192], 2.0);
        q.push(&[i16::MAX, i16::MIN], 2.0);
        q.push(&[16384, -16384], 0.5);
        let s = q.shared.lock().unwrap();
        assert_eq!(s.samples, [0.25, -0.5, 1.0, -1.0, 0.25, -0.25]);
    }
}

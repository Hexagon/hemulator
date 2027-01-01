//! The sound of a machine, as the client wants it: 48,000 stereo frames per second

use emu_frontend::session::SAMPLE_RATE;
use emu_stream::SOUND_RATE;
use std::f32::consts::PI;

/// The rates have this in common, so there are `UP` places between two frames
const COMMON: u32 = 300;
const UP: usize = (SOUND_RATE / COMMON) as usize;
const DOWN: usize = (SAMPLE_RATE / COMMON) as usize;
/// How many frames go into one
const TAPS: usize = 16;
/// What the filter lets through, of half the lower rate
const PASS: f32 = 0.95;

/// Changes the rate and the volume
pub struct Converter {
    /// For each place between two frames, how much of the frames around it
    filter: Vec<[f32; TAPS]>,
    frames: Vec<[f32; 2]>,
    /// Of the next frame that goes out, from the first one in `frames`, in 1/`UP`
    place: usize,
}

impl Converter {
    pub fn new() -> Self {
        let filter = (0..UP)
            .map(|place| {
                let mut taps = [0.0; TAPS];
                for (i, tap) in taps.iter_mut().enumerate() {
                    let middle = (TAPS / 2 - 1) as f32 + place as f32 / UP as f32;
                    let x = i as f32 - middle;
                    let sinc = match x * PI * PASS {
                        0.0 => 1.0,
                        x => x.sin() / x,
                    };
                    // Hann's window
                    *tap = sinc * (1.0 + (x * PI / (TAPS / 2) as f32).cos());
                }
                let sum: f32 = taps.iter().sum();
                taps.map(|tap| tap / sum)
            })
            .collect();
        Self {
            filter,
            frames: vec![[0.0; 2]; TAPS - 1],
            place: 0,
        }
    }

    /// `samples` as a machine gives them for `frames` stereo frames: interleaved stereo if
    /// the length fits, and otherwise mono, which may be too short
    pub fn convert(&mut self, samples: &[i16], frames: usize, gain: f32) -> Vec<i16> {
        let value = |at: usize| {
            samples
                .get(at)
                .map_or(0.0, |&sample| f32::from(sample) * gain)
        };
        if samples.len() == frames * 2 {
            self.frames
                .extend((0..frames).map(|at| [value(at * 2), value(at * 2 + 1)]));
        } else {
            self.frames.extend((0..frames).map(|at| [value(at); 2]));
        }
        let mut out = Vec::with_capacity(frames * 2 * UP / DOWN + 4);
        while let Some(around) = self.frames.get(self.place / UP..self.place / UP + TAPS) {
            let filter = &self.filter[self.place % UP];
            for side in 0..2 {
                let sum: f32 = around.iter().zip(filter).map(|(a, b)| a[side] * b).sum();
                out.push(sum.round() as i16);
            }
            self.place += DOWN;
        }
        let used = self.place / UP;
        self.frames.drain(..used.min(self.frames.len()));
        self.place -= used * UP;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize, hertz: f32, rate: f32) -> Vec<i16> {
        let value = |at: usize| (at as f32 * hertz * 2.0 * PI / rate).sin() * 10_000.0;
        (0..frames).flat_map(|at| [value(at) as i16, 0]).collect()
    }

    #[test]
    fn a_tone_stays_the_same_tone() {
        for hertz in [100.0, 1000.0, 8000.0] {
            let source = tone(44_100, hertz, 44_100.0);
            let mut converter = Converter::new();
            // In parts as long as a picture, which are not all the same
            let mut out = Vec::new();
            let mut rest = &source[..];
            for frames in [735, 734, 736].into_iter().cycle() {
                let (part, after) = rest.split_at((frames * 2).min(rest.len()));
                out.extend(converter.convert(part, part.len() / 2, 1.0));
                rest = after;
                if rest.is_empty() {
                    break;
                }
            }
            assert!(
                (47_980..=48_000).contains(&(out.len() / 2)),
                "{}",
                out.len()
            );
            // The filter looks back, so the tone comes later by a part of a frame that it
            // knows: compare with the amplitude and the frequency
            let left: Vec<f32> = out.iter().step_by(2).map(|&s| f32::from(s)).collect();
            let (mut a, mut b) = (0.0f64, 0.0f64);
            let middle = &left[1000..41_000];
            for (at, &sample) in middle.iter().enumerate() {
                let angle = at as f64 * f64::from(hertz) * std::f64::consts::TAU / 48_000.0;
                a += f64::from(sample) * angle.sin() * 2.0 / 40_000.0;
                b += f64::from(sample) * angle.cos() * 2.0 / 40_000.0;
            }
            let error = middle.iter().enumerate().map(|(at, &sample)| {
                let angle = at as f64 * f64::from(hertz) * std::f64::consts::TAU / 48_000.0;
                (f64::from(sample) - a * angle.sin() - b * angle.cos()).abs()
            });
            assert!(
                (a.hypot(b) - 10_000.0).abs() < 200.0,
                "{hertz}: {}",
                a.hypot(b)
            );
            assert!(error.fold(0.0, f64::max) < 100.0, "{hertz}");
            assert!(out.iter().skip(1).step_by(2).all(|&right| right == 0));
        }
    }

    #[test]
    fn mono_goes_to_both_sides_and_loud_sound_is_cut_off() {
        let out = Converter::new().convert(&[30_000; 400], 500, 2.0);
        assert!(out.chunks(2).all(|frame| frame[0] == frame[1]));
        assert!(out[200..400].iter().all(|&sample| sample == i16::MAX));
        assert!(out.ends_with(&[0, 0]));
    }
}

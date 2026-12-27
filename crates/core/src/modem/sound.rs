//! What the speaker of a modem lets out: the relay, the dial tone, the digits
//! and how two modems agree on a speed.
//!
//! The sound is made from the signals themselves, at the frequencies and rates
//! of the recommendations, and then limited to the band of a telephone line. A
//! call is a list of [`Sound`]s with their time and level, so the two ends of
//! the line can talk at once. Nothing decodes the signals: bits are random where
//! the ear cannot tell.
//!
//! # References
//! - ITU-T V.8 (answer tone ANSam, call menu), V.8 bis (capabilities exchange),
//!   V.21 (300 bit/s), V.34 (line probing, training), V.90 (56K downstream)
//! - ITU-T Q.23 (push-button frequencies), E.180 (dial, ringing and busy tones)

use std::collections::VecDeque;
use std::f64::consts::TAU;

/// Samples per second that the speaker gives
pub const OUTPUT_RATE: u32 = 44_100;
const RATE: f64 = OUTPUT_RATE as f64;
/// Most samples that wait to be fetched
const QUEUE: usize = OUTPUT_RATE as usize / 4;
/// Sample value of a signal of level 1
const FULL_SCALE: f64 = 18_000.0;

/// One signal on the line
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Signal {
    /// The relay, or a pulse of a pulse dial
    Click,
    /// Two steady tones (the same twice for one)
    Tones(f64, f64),
    /// V.8 ANSam: 2100 Hz that turns around every 450 ms, to switch off the echo
    /// cancellers of the network, with a 15 Hz wobble
    Answer,
    /// V.21: 300 bit/s, one tone for a mark and one for a space
    Fsk { mark: f64, space: f64 },
    /// V.34 INFO sequences: 600 bit/s, the phase turns around for a one
    Info { carrier: f64 },
    /// V.34 tones A and B, whose phase reversals measure the delay of the line
    Turning(f64),
    /// V.34 line probing: tones from 150 to 3750 Hz at once
    Probe,
    /// Training with two alternating points (V.34 signal S)
    Alternating { carrier: f64, baud: f64 },
    /// Scrambled training and data, `points` to a side of the constellation
    Scrambled {
        carrier: f64,
        baud: f64,
        points: u32,
    },
    /// V.90 digital impulse learning: short pulses 8000 / `every` times a second
    Impulses { every: f64 },
}

/// A signal with its place in time, in seconds
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sound {
    pub start: f64,
    pub end: f64,
    pub level: f64,
    pub signal: Signal,
}

/// Random but always the same bits
fn noise(n: u64) -> u64 {
    let mut x = n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ x >> 31
}

fn sine(cycles: f64) -> f64 {
    (cycles.fract() * TAU).sin()
}

/// Value of a sequence with one number per symbol, on its way from one to the next
fn between(at: f64, value: impl Fn(u64) -> f64) -> f64 {
    let n = at.floor();
    // Most of the change is in the middle of a symbol
    let part = 0.5 - 0.5 * ((at - n) * TAU / 2.0).cos();
    let n = n as u64;
    value(n) * (1.0 - part) + value(n + 1) * part
}

impl Signal {
    /// The signal `t` seconds after it began, about 1 at its peaks. `phase` is
    /// for the signals that need to remember where they are.
    fn at(self, t: f64, phase: &mut f64) -> f64 {
        match self {
            Signal::Click => (-t * 900.0).exp() * sine(t * 1400.0) * 1.5,
            Signal::Tones(a, b) => (sine(a * t) + sine(b * t)) / 2.0,
            Signal::Answer => {
                let turned = (t / 0.45) as u64 % 2 == 1;
                let wobble = 1.0 + 0.2 * sine(15.0 * t);
                let tone = sine(2100.0 * t) * wobble / 1.2;
                if turned {
                    -tone
                } else {
                    tone
                }
            }
            Signal::Fsk { mark, space } => {
                let bit = (t * 300.0) as u64;
                // Each menu begins with ten ones and a sync pattern
                let ones = bit % 80 < 10;
                let frequency = if ones || noise(bit % 80) & 1 != 0 {
                    mark
                } else {
                    space
                };
                *phase = (*phase + frequency / RATE).fract();
                sine(*phase)
            }
            Signal::Info { carrier } => {
                let turns = |n: u64| (0..=n % 64).filter(|&i| noise(i) & 1 != 0).count();
                let sign = between(t * 600.0, |n| 1.0 - 2.0 * (turns(n) % 2) as f64);
                sine(carrier * t) * sign
            }
            Signal::Turning(frequency) => {
                let sign = if (t / 0.06) as u64 % 2 == 1 {
                    -1.0
                } else {
                    1.0
                };
                sine(frequency * t) * sign
            }
            Signal::Probe => {
                // 900, 1200, 1800 and 2400 Hz are left out
                let tones = (1..=25u64).filter(|k| ![6, 8, 12, 16].contains(k));
                let turned = [1, 5, 7, 9, 10, 13, 19, 20, 21, 23, 24];
                let sum: f64 = tones
                    .map(|k| {
                        let half = if turned.contains(&k) { 0.5 } else { 0.0 };
                        sine(150.0 * k as f64 * t + 0.25 + half)
                    })
                    .sum();
                sum / 7.0
            }
            Signal::Alternating { carrier, baud } => {
                let real = between(baud * t, |n| 1.0 - 2.0 * (n % 2) as f64);
                (sine(carrier * t + 0.25) * real + sine(carrier * t)) * 0.6
            }
            Signal::Scrambled {
                carrier,
                baud,
                points,
            } => {
                let points = u64::from(points);
                let point = |n: u64, axis: u64| {
                    let step = noise(n * 2 + axis) % points;
                    (2 * step + 1) as f64 / points as f64 - 1.0
                };
                let real = between(baud * t, |n| point(n, 0));
                let imaginary = between(baud * t, |n| point(n, 1));
                sine(carrier * t + 0.25) * real - sine(carrier * t) * imaginary
            }
            Signal::Impulses { every } => {
                let at = t * 8000.0 / every;
                let sign = 1.0 - 2.0 * (noise(at as u64 / 4) & 1) as f64;
                (-at.fract() * every / 2.0).exp() * sign * 2.0
            }
        }
    }
}

/// Collects the sounds of a call one after the other
#[derive(Debug, Default)]
pub struct Score {
    pub sounds: Vec<Sound>,
    /// Where the next sound begins
    pub now: f64,
}

/// Levels of this end of the line and of the other one
const NEAR: f64 = 0.55;
const FAR: f64 = 0.4;

impl Score {
    /// Put in a signal `after` seconds from now without moving on
    pub fn put(&mut self, after: f64, seconds: f64, level: f64, signal: Signal) {
        let start = self.now + after;
        self.sounds.push(Sound {
            start,
            end: start + seconds,
            level,
            signal,
        });
    }

    pub fn add(&mut self, seconds: f64, level: f64, signal: Signal) {
        self.put(0.0, seconds, level, signal);
        self.now += seconds;
    }

    pub fn wait(&mut self, seconds: f64) {
        self.now += seconds;
    }

    /// Dial a digit with tones, `seconds` for the tones and as much for the pause
    pub fn tone_digit(&mut self, digit: char, seconds: f64) {
        const ROWS: [f64; 4] = [697.0, 770.0, 852.0, 941.0];
        const COLUMNS: [f64; 4] = [1209.0, 1336.0, 1477.0, 1633.0];
        if let Some(key) = "123A456B789C*0#D".find(digit) {
            let tones = Signal::Tones(ROWS[key / 4], COLUMNS[key % 4]);
            self.add(seconds, NEAR, tones);
            self.wait(seconds);
        }
    }

    /// Dial a digit with pulses, ten a second
    pub fn pulse_digit(&mut self, digit: char) {
        if let Some(value) = digit.to_digit(10) {
            for _ in 0..if value == 0 { 10 } else { value } {
                self.put(0.0, 0.02, 1.0, Signal::Click);
                self.put(0.06, 0.02, 0.8, Signal::Click);
                self.wait(0.1);
            }
            self.wait(0.7);
        }
    }

    pub fn dial_tone(&mut self, seconds: f64) {
        self.add(seconds, 0.35, Signal::Tones(350.0, 440.0));
    }

    pub fn ring(&mut self) {
        self.add(2.0, 0.3, Signal::Tones(440.0, 480.0));
    }

    pub fn busy(&mut self) {
        self.add(0.5, 0.35, Signal::Tones(480.0, 620.0));
        self.wait(0.5);
    }

    /// The other modem picks up the telephone and the two agree on V.34
    /// (28,800 bit/s)
    pub fn handshake_v34(&mut self) {
        self.pick_up();
        self.menus();
        self.probing();
        // Phase 3: the answering modem trains the equalizer of the other one,
        // and then the other way around
        self.training(FAR, 1829.0, 3200.0, 1.3);
        self.training(NEAR, 1920.0, 3200.0, 1.3);
        self.full_duplex(1829.0, 1920.0, 2.2);
    }

    /// The same for V.90 (56,000 bit/s to this end)
    pub fn handshake_v90(&mut self) {
        self.pick_up();
        // V.8 bis: "can you do 56K?" before the answer tone
        self.add(0.4, FAR, Signal::Tones(1375.0, 2002.0));
        self.add(0.1, FAR, Signal::Tones(400.0, 400.0));
        self.wait(0.35);
        self.add(0.4, NEAR, Signal::Tones(1529.0, 2225.0));
        self.add(0.1, NEAR, Signal::Tones(1900.0, 1900.0));
        let (mark, space) = (980.0, 1180.0);
        self.add(0.55, NEAR, Signal::Fsk { mark, space });
        let (mark, space) = (1650.0, 1850.0);
        self.add(0.45, FAR, Signal::Fsk { mark, space });
        self.wait(0.2);
        self.menus();
        self.probing();
        // Phase 3: the modem at home first, then the digital one, which sends
        // levels of the telephone network instead of a carrier
        self.training(NEAR, 1920.0, 3200.0, 1.4);
        let (carrier, baud) = (2000.0, 4000.0);
        self.add(0.12, FAR, Signal::Alternating { carrier, baud });
        self.scrambled(1.5, FAR, 2000.0, 4000.0, 2);
        // Digital impulse learning
        for every in [12.0, 6.0, 24.0] {
            self.add(0.35, FAR, Signal::Impulses { every });
        }
        self.scrambled(0.8, FAR, 2000.0, 4000.0, 8);
        self.training(NEAR, 1920.0, 3200.0, 0.6);
        self.full_duplex(2000.0, 1920.0, 3.0);
    }

    fn scrambled(&mut self, seconds: f64, level: f64, carrier: f64, baud: f64, points: u32) {
        let signal = Signal::Scrambled {
            carrier,
            baud,
            points,
        };
        self.add(seconds, level, signal);
    }

    fn pick_up(&mut self) {
        self.add(0.02, 0.5, Signal::Click);
        self.wait(0.6);
    }

    /// V.8: the answer tone, and a list of what each modem can do
    fn menus(&mut self) {
        self.put(0.0, 2.3, FAR, Signal::Answer);
        let (mark, space) = (980.0, 1180.0);
        self.put(1.5, 1.75, NEAR, Signal::Fsk { mark, space });
        let (mark, space) = (1650.0, 1850.0);
        self.put(2.3, 0.95, FAR, Signal::Fsk { mark, space });
        self.wait(3.25 + 0.075);
    }

    /// V.34 phase 2: how good is the line?
    fn probing(&mut self) {
        self.put(0.0, 0.1, NEAR, Signal::Info { carrier: 1200.0 });
        self.put(0.1, 0.36, NEAR, Signal::Turning(1200.0));
        self.put(0.03, 0.1, FAR, Signal::Info { carrier: 2400.0 });
        self.put(0.13, 0.24, FAR, Signal::Turning(2400.0));
        self.wait(0.46);
        for level in [FAR, NEAR] {
            self.add(0.16, level * 1.6, Signal::Probe);
            self.add(0.45, level * 0.8, Signal::Probe);
            let answer = if level == FAR { 1200.0 } else { 2400.0 };
            self.put(-0.1, 0.2, FAR, Signal::Turning(answer));
            self.wait(0.1);
        }
        self.add(0.1, NEAR, Signal::Info { carrier: 1200.0 });
        self.add(0.1, FAR, Signal::Info { carrier: 2400.0 });
        self.wait(0.075);
    }

    /// V.34 phase 3 from one end
    fn training(&mut self, level: f64, carrier: f64, baud: f64, seconds: f64) {
        self.add(0.05, level, Signal::Alternating { carrier, baud });
        self.scrambled(0.09, level, carrier, baud / 6.0, 2);
        self.scrambled(seconds, level, carrier, baud, 2);
        self.wait(0.02);
    }

    /// V.34 phase 4 and the first data, in both directions at once
    fn full_duplex(&mut self, far: f64, near: f64, seconds: f64) {
        let baud = 3200.0;
        for (level, carrier) in [(FAR, far), (NEAR, near)] {
            self.put(0.0, 0.05, level, Signal::Alternating { carrier, baud });
            let points = 4;
            let training = Signal::Scrambled {
                carrier,
                baud,
                points,
            };
            self.put(0.05, seconds - 0.05, level, training);
        }
        self.wait(seconds);
    }
}

/// Passes the band of a telephone line
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Telephone {
    /// Input and output of the two high pass stages
    high: [(f64, f64); 2],
    low: [f64; 3],
}

impl Telephone {
    fn filter(&mut self, mut v: f64) -> f64 {
        const HIGH: f64 = 0.965; // 250 Hz
        const LOW: f64 = 0.42; // 3700 Hz
        for (input, output) in &mut self.high {
            *output = HIGH * (*output + v - *input);
            *input = v;
            v = *output;
        }
        for state in &mut self.low {
            *state += LOW * (v - *state);
            v = *state;
        }
        v
    }
}

/// The speaker, playing the sounds of a call
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Speaker {
    /// The sounds that have not ended, with what they need to remember
    sounds: Vec<(Sound, f64)>,
    /// Seconds since [`play`](Self::play)
    time: f64,
    /// Nanoseconds times [`OUTPUT_RATE`] since the last sample
    owed: u64,
    telephone: Telephone,
    samples: VecDeque<i16>,
    last: i16,
}

impl Speaker {
    /// Play other sounds from now on
    pub fn play(&mut self, sounds: Vec<Sound>) {
        self.sounds = sounds.into_iter().map(|sound| (sound, 0.0)).collect();
        self.time = 0.0;
    }

    /// Let time pass, with the volume from 0 to 1
    pub fn advance(&mut self, ns: u64, volume: f64) {
        if self.sounds.is_empty() && self.last == 0 && self.samples.is_empty() {
            self.owed = 0;
            return;
        }
        self.owed += ns * u64::from(OUTPUT_RATE);
        while self.owed >= 1_000_000_000 {
            self.owed -= 1_000_000_000;
            let sample = self.sample() * volume * FULL_SCALE;
            if self.samples.len() < QUEUE {
                self.samples.push_back(sample as i16);
            }
        }
    }

    fn sample(&mut self) -> f64 {
        let now = self.time;
        self.time += 1.0 / RATE;
        self.sounds.retain(|(sound, _)| sound.end > now);
        let mut sum = 0.0;
        for (sound, phase) in &mut self.sounds {
            if sound.start <= now {
                sum += sound.signal.at(now - sound.start, phase) * sound.level;
            }
        }
        self.telephone.filter(sum)
    }

    /// The next sample at [`OUTPUT_RATE`]
    pub fn output(&mut self) -> i16 {
        self.last = match self.samples.pop_front() {
            Some(sample) => sample,
            // Not made yet, or silence: no step in the sound
            None => (i32::from(self.last) * 15 / 16) as i16,
        };
        self.last
    }

    /// Drop sound when more than `count` samples wait, so that it does not lag
    pub fn limit_waiting(&mut self, count: usize) {
        let extra = self.samples.len().saturating_sub(count);
        self.samples.drain(..extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strength of `frequency` in `samples`
    fn strength(samples: &[f64], frequency: f64) -> f64 {
        let (mut real, mut imaginary) = (0.0, 0.0);
        for (i, sample) in samples.iter().enumerate() {
            let angle = TAU * frequency * i as f64 / RATE;
            real += sample * angle.cos();
            imaginary += sample * angle.sin();
        }
        real.hypot(imaginary) * 2.0 / samples.len() as f64
    }

    fn play(score: Score, from: f64, seconds: f64) -> Vec<f64> {
        let mut speaker = Speaker::default();
        speaker.play(score.sounds);
        let skip = (from * RATE) as usize;
        for _ in 0..skip {
            speaker.sample();
        }
        (0..(seconds * RATE) as usize)
            .map(|_| speaker.sample())
            .collect()
    }

    #[test]
    fn digits_have_the_tones_of_the_keypad() {
        for (digit, row, column) in [('1', 697.0, 1209.0), ('8', 852.0, 1336.0)] {
            let mut score = Score::default();
            score.tone_digit(digit, 0.1);
            assert_eq!(score.now, 0.2);
            let samples = play(score, 0.01, 0.08);
            for other in [697.0, 770.0, 852.0, 941.0, 1209.0, 1336.0, 1477.0] {
                let heard = strength(&samples, other) > 0.12;
                assert_eq!(heard, other == row || other == column, "{digit} {other}");
            }
        }
    }

    #[test]
    fn the_handshake_begins_with_the_answer_tone() {
        let mut score = Score::default();
        score.handshake_v34();
        assert!((8.0..14.0).contains(&score.now), "{}", score.now);
        let samples = play(score, 0.65, 0.4);
        assert!(strength(&samples, 2100.0) > 0.15);
        assert!(strength(&samples, 1650.0) < 0.02);
    }

    #[test]
    fn everything_stays_within_the_telephone_band_and_the_scale() {
        for handshake in [Score::handshake_v34, Score::handshake_v90] {
            let mut score = Score::default();
            handshake(&mut score);
            let samples = play(score, 0.0, 6.0);
            let peak = samples.iter().fold(0.0f64, |peak, v| peak.max(v.abs()));
            assert!((0.4..2.4).contains(&peak), "{peak}");
            // The training is loud in the middle of the band, not above it
            let training = &samples[samples.len() - 20_000..];
            let around = |from: u32| -> f64 {
                let tones = (0..20).map(|i| f64::from(from + i * 13));
                tones.map(|f| strength(training, f)).sum()
            };
            assert!(around(1800) > 5.0 * around(8000));
        }
    }

    #[test]
    fn silence_makes_no_samples_and_old_sound_is_dropped() {
        let mut speaker = Speaker::default();
        speaker.advance(100_000_000, 1.0);
        assert!(speaker.samples.is_empty());
        let mut score = Score::default();
        score.ring();
        speaker.play(score.sounds);
        speaker.advance(100_000_000, 1.0);
        assert_eq!(speaker.samples.len(), 4410);
        speaker.limit_waiting(735);
        assert_eq!(speaker.samples.len(), 735);
        assert!((0..735).any(|_| speaker.output().abs() > 1000));
    }
}

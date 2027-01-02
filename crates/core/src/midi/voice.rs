//! One note of one sample: pitch, filter, volume and what changes them

use super::soundfont::{generator, Region};
use super::SAMPLE_RATE;

/// Frames between changes of pitch, filter and volume: 1.5 ms
pub const BLOCK: usize = 64;

const RATE: f32 = SAMPLE_RATE as f32;
/// Envelopes of the volume are linear in dB, over this range
const RANGE_DB: f32 = 100.0;
/// Below this part of the range, a voice is over
const SILENT: f32 = 0.05;

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Samples of a time in 1200ths of an octave from one second
fn time(cents: i32) -> f32 {
    2f32.powf(cents.clamp(-12_000, 8_000) as f32 / 1200.0) * RATE
}

/// A frequency in 1200ths of an octave from the one of key 0
fn frequency(cents: f32) -> f32 {
    8.175_8 * 2f32.powf(cents / 1200.0)
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum Stage {
    Delay,
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Envelope {
    stage: Stage,
    level: f32,
    /// Samples left of the delay or hold
    left: f32,
    /// Change in a sample
    attack: f32,
    decay: f32,
    release: f32,
    hold: f32,
    sustain: f32,
}

impl Envelope {
    /// From the generators that start at `first`
    fn new(generators: &[i32; generator::COUNT], first: usize, key: i32) -> Self {
        let at = |offset: usize| generators[first + offset];
        // Higher keys can have shorter times
        let scaled = |v: i32, by: i32| time(v + (60 - key) * by);
        Self {
            stage: Stage::Delay,
            level: 0.0,
            left: time(at(0)),
            attack: 1.0 / time(at(1)),
            hold: scaled(at(2), at(6)),
            decay: 1.0 / scaled(at(3), at(7)),
            sustain: (1.0 - at(4) as f32 / 1000.0).clamp(0.0, 1.0),
            // A shorter one would click
            release: 1.0 / time(at(5)).max(0.01 * RATE),
        }
    }

    /// Longer or shorter times. Own choice, since GS gives no unit: the attack
    /// doubles with 8 steps, from 10 ms at least, and the others with 16.
    fn modify(&mut self, tone: &Tone) {
        let times = |v: i8, steps: f32| 2f32.powf(v as f32 / steps);
        if tone.attack > 0 {
            self.attack = self.attack.min(1.0 / (0.01 * RATE));
        }
        self.attack /= times(tone.attack, 8.0);
        self.decay /= times(tone.decay, 16.0);
        let release = self.release / times(tone.release, 16.0);
        self.release = release.min(1.0 / (0.01 * RATE));
    }

    fn advance(&mut self, mut samples: f32) {
        while samples > 0.0 {
            match self.stage {
                Stage::Delay | Stage::Hold => {
                    let step = samples.min(self.left);
                    self.left -= step;
                    samples -= step;
                    if self.left <= 0.0 {
                        self.stage = if self.stage == Stage::Delay {
                            Stage::Attack
                        } else {
                            Stage::Decay
                        };
                    }
                }
                Stage::Attack => {
                    let step = (1.0 - self.level) / self.attack;
                    if step > samples {
                        self.level += self.attack * samples;
                        return;
                    }
                    samples -= step;
                    self.level = 1.0;
                    self.left = self.hold;
                    self.stage = Stage::Hold;
                }
                Stage::Decay => {
                    self.level -= self.decay * samples;
                    if self.level <= self.sustain {
                        self.level = self.sustain;
                        self.stage = Stage::Sustain;
                    }
                    return;
                }
                Stage::Sustain => return,
                Stage::Release => {
                    self.level = (self.level - self.release * samples).max(0.0);
                    return;
                }
            }
        }
    }

    /// As the volume: linear in the attack, then in dB
    fn gain(&self) -> f32 {
        match self.stage {
            Stage::Delay | Stage::Attack => self.level,
            _ => db_to_gain((self.level - 1.0) * RANGE_DB),
        }
    }

    /// As a change of pitch and filter: the attack is convex
    fn amount(&self) -> f32 {
        match self.stage {
            Stage::Attack if self.level > 0.0 => (1.0 + self.level.log10() * 40.0 / 96.0).max(0.0),
            _ => self.level,
        }
    }

    fn release(&mut self, volume: bool) {
        if self.stage == Stage::Release {
            return;
        }
        if volume {
            // To dB, from where the attack is
            self.level = (1.0 + 20.0 * self.gain().max(1e-6).log10() / RANGE_DB).max(0.0);
        } else {
            self.level = self.amount();
        }
        self.stage = Stage::Release;
    }
}

/// What a new note gets from its channel, and keeps
#[derive(Debug, Clone)]
pub struct Tone {
    /// -64 to 63, 0 for the sound as it is
    pub attack: i8,
    pub decay: i8,
    pub release: i8,
    pub vibrato_delay: i8,
    pub cents: f32,
    pub gain: f32,
    /// -500 to 500, instead of the place that the sound has
    pub pan: Option<f32>,
    /// Parts of what the channel sends to the effects
    pub reverb: f32,
    pub chorus: f32,
}

impl Default for Tone {
    fn default() -> Self {
        Self {
            attack: 0,
            decay: 0,
            release: 0,
            vibrato_delay: 0,
            cents: 0.0,
            gain: 1.0,
            pan: None,
            reverb: 1.0,
            chorus: 1.0,
        }
    }
}

/// A slow triangle wave
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Lfo {
    delay: f32,
    step: f32,
    phase: f32,
}

impl Lfo {
    fn new(delay: i32, cents: i32) -> Self {
        Self {
            delay: time(delay),
            step: frequency(cents.clamp(-16_000, 4500) as f32) / RATE,
            phase: 0.0,
        }
    }

    /// `rate` is how much faster than its own it runs
    fn advance(&mut self, samples: f32, rate: f32) {
        let running = (samples - self.delay).max(0.0);
        self.delay = (self.delay - samples).max(0.0);
        self.phase = (self.phase + running * self.step * rate).fract();
    }

    /// Starts at 0 and goes up
    fn value(&self) -> f32 {
        1.0 - 4.0 * ((self.phase + 0.25).fract() - 0.5).abs()
    }
}

/// A resonant low-pass filter of the second order (from Robert
/// Bristow-Johnson's cookbook)
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Filter {
    b: f32,
    a: [f32; 2],
    state: [f32; 2],
    /// Not a number before the first setting
    #[serde(with = "crate::serde_state::f32_bit")]
    cents: f32,
    #[serde(default)]
    q: i32,
    on: bool,
}

impl Filter {
    fn set(&mut self, cents: f32, q: i32) {
        // This is above what the ear hears
        self.on = cents < 13_500.0 || q > 0;
        if !self.on {
            self.state = [0.0; 2];
            return;
        }
        if self.cents == cents && self.q == q {
            return;
        }
        self.cents = cents;
        self.q = q;
        // The peak is over the level of low tones by q tenths of dB, which get
        // half of that weaker
        let q = db_to_gain(q.clamp(0, 960) as f32 / 10.0 - 3.01);
        let w = std::f32::consts::TAU * frequency(cents).clamp(20.0, RATE * 0.45) / RATE;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let scale = 1.0 / (1.0 + alpha);
        self.b = (1.0 - cos) / 2.0 * scale / (q * std::f32::consts::SQRT_2).max(1.0).sqrt();
        self.a = [-2.0 * cos * scale, (1.0 - alpha) * scale];
    }

    fn filter(&mut self, v: f32) -> f32 {
        let out = self.b * v + self.state[0];
        self.state[0] = 2.0 * self.b * v - self.a[0] * out + self.state[1];
        self.state[1] = self.b * v - self.a[1] * out;
        out
    }
}

/// What the channel of a voice sets, in the units of a voice
#[derive(Debug, Clone, Copy, Default)]
pub struct Controls {
    pub cents: f32,
    pub gain: f32,
    /// -500 to 500
    pub pan: f32,
    /// More vibrato, or less, in cents
    pub vibrato: f32,
    /// How much faster than its own it is
    pub vibrato_rate: f32,
    /// Added to the one of the sound, in cents
    pub cutoff: f32,
    /// Added to the one of the sound, in tenths of dB
    pub resonance: i32,
    pub reverb: f32,
    pub chorus: f32,
}

/// Where a voice adds its sound
pub struct Buses<'a> {
    pub dry: &'a mut [[f32; 2]; BLOCK],
    pub reverb: &'a mut [f32; BLOCK],
    pub chorus: &'a mut [f32; BLOCK],
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Voice {
    pub channel: u8,
    pub key: u8,
    /// The key is down
    pub held: bool,
    /// The sostenuto pedal was pressed while the key was down
    pub caught: bool,
    region: Region,
    /// In the sample, with 32 bits after the point
    position: u64,
    looping: bool,
    until_release: bool,
    cents: f32,
    gain: f32,
    /// Instead of the place of the sound
    #[serde(default)]
    pan: Option<f32>,
    /// Parts of the reverb and chorus of the channel
    #[serde(default = "whole")]
    sends: [f32; 2],
    volume: Envelope,
    modulation: Envelope,
    mod_lfo: Lfo,
    vib_lfo: Lfo,
    filter: Filter,
    /// Gain at the end of the last block, for both sides
    sides: Option<[f32; 2]>,
}

/// For save states from before voices had their own parts
fn whole() -> [f32; 2] {
    [1.0; 2]
}

impl std::fmt::Debug for Voice {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Voice")
            .field("channel", &self.channel)
            .field("key", &self.key)
            .field("held", &self.held)
            .finish()
    }
}

impl Voice {
    /// Find the samples again after loading a save state. False if `font` has
    /// no such sound.
    pub fn find_samples(&mut self, font: &super::soundfont::SoundFont) -> bool {
        let (bank, program, key, velocity, index) = self.region.source;
        let mut regions = font.regions(bank, program, key, velocity);
        if index >= regions.len() {
            return false;
        }
        self.region.pcm = regions.swap_remove(index).pcm;
        self.region.loop_end <= self.region.pcm.len()
    }

    pub fn new(channel: u8, key: u8, velocity: u8, mut region: Region, tone: &Tone) -> Self {
        use generator::*;
        let g = region.generators;
        // A zone can sound the same for all keys or velocities
        let fixed = |v: i32, played: u8| if v >= 0 { v } else { played as i32 };
        let (note, velocity) = (
            fixed(g[KEY], key),
            fixed(g[VELOCITY], velocity).clamp(1, 127),
        );

        let moved = |v: usize, fine: usize, coarse: usize| {
            let by = g[fine] as i64 + g[coarse] as i64 * 32_768;
            (v as i64 + by).clamp(0, region.pcm.len() as i64) as usize
        };
        let start = moved(0, START, START_COARSE);
        let loop_start = moved(region.loop_start, LOOP_START, LOOP_START_COARSE);
        let loop_end = moved(region.loop_end, LOOP_END, LOOP_END_COARSE);
        region.loop_start = loop_start;
        region.loop_end = loop_end;

        let root = match g[ROOT_KEY] {
            v @ 0..=127 => v,
            _ => region.root_key as i32,
        };
        let cents = (note - root) * g[SCALE_TUNING]
            + g[COARSE_TUNE] * 100
            + g[FINE_TUNE]
            + region.correction as i32;
        // The volume goes with the square of the velocity. The hardware that
        // this format was made for attenuates by 0.4 times what is set, and
        // banks count on that.
        let gain = (velocity as f32 / 127.0).powi(2)
            * db_to_gain((g[ATTENUATION] as f32 * -0.04).min(12.0));
        let envelope = |first| {
            let mut envelope = Envelope::new(&g, first, note);
            envelope.modify(tone);
            envelope
        };
        let mut vib_lfo = Lfo::new(g[VIB_LFO_DELAY], g[VIB_LFO_FREQUENCY]);
        // Own choice: 25 ms for a step
        vib_lfo.delay = (vib_lfo.delay + tone.vibrato_delay as f32 * 0.025 * RATE).max(0.0);
        Self {
            channel,
            key,
            held: true,
            caught: false,
            position: (start as u64) << 32,
            looping: g[SAMPLE_MODES] & 1 != 0 && loop_end >= loop_start + 2,
            until_release: g[SAMPLE_MODES] & 3 == 3,
            cents: cents as f32 + tone.cents,
            gain: gain * tone.gain,
            pan: tone.pan,
            sends: [tone.reverb, tone.chorus],
            volume: envelope(VOL_ENV),
            modulation: envelope(MOD_ENV),
            mod_lfo: Lfo::new(g[MOD_LFO_DELAY], g[MOD_LFO_FREQUENCY]),
            vib_lfo,
            filter: Filter {
                cents: f32::NAN,
                ..Filter::default()
            },
            sides: None,
            region,
        }
    }

    pub fn exclusive_class(&self) -> i32 {
        self.region.generators[generator::EXCLUSIVE_CLASS]
    }

    pub fn is_released(&self) -> bool {
        self.volume.stage == Stage::Release
    }

    pub fn release(&mut self) {
        self.held = false;
        self.caught = false;
        self.volume.release(true);
        self.modulation.release(false);
        self.looping &= !self.until_release;
    }

    /// Stop at once, but without a click
    pub fn stop(&mut self) {
        self.release();
        self.volume.release = 1.0 / (0.01 * RATE);
    }

    /// How loud it is now
    pub fn loudness(&self) -> f32 {
        self.volume.gain() * self.gain
    }

    /// Add a block of sound; false when the voice is over
    pub fn render(&mut self, controls: &Controls, out: &mut Buses) -> bool {
        use generator::*;
        let g = &self.region.generators;
        let samples = BLOCK as f32;
        let first = self.sides.is_none();
        self.volume.advance(samples);
        self.modulation.advance(samples);
        self.mod_lfo.advance(samples, 1.0);
        self.vib_lfo.advance(samples, controls.vibrato_rate);
        if matches!(
            self.volume.stage,
            Stage::Decay | Stage::Sustain | Stage::Release
        ) && self.volume.level < SILENT
        {
            return false;
        }
        let (envelope, lfo) = (self.modulation.amount(), self.mod_lfo.value());
        let sum = |by_envelope: usize, by_lfo: usize| {
            envelope * g[by_envelope] as f32 + lfo * g[by_lfo] as f32
        };

        // Less vibrato than none would be vibrato again
        let own = g[VIB_LFO_TO_PITCH] as f32;
        let vibrato = (own.abs() + controls.vibrato).max(0.0).copysign(own);
        let cents = self.cents
            + controls.cents
            + sum(MOD_ENV_TO_PITCH, MOD_LFO_TO_PITCH)
            + self.vib_lfo.value() * vibrato;
        let step = self.region.rate as f64 / SAMPLE_RATE as f64 * 2f64.powf(cents as f64 / 1200.0);
        let step = (step.min(1000.0) * 4_294_967_296.0) as u64;

        let cutoff =
            g[FILTER_CUTOFF] as f32 + sum(MOD_ENV_TO_FILTER, MOD_LFO_TO_FILTER) + controls.cutoff;
        self.filter
            .set(cutoff, (g[FILTER_Q] + controls.resonance).max(0));

        let gain = self.volume.gain()
            * self.gain
            * controls.gain
            * db_to_gain(lfo * g[MOD_LFO_TO_VOLUME] as f32 / 10.0)
            / 32_768.0;
        let pan = (self.pan.unwrap_or(g[PAN] as f32) + controls.pan).clamp(-500.0, 500.0);
        let (right, left) = ((pan / 1000.0 + 0.5) * std::f32::consts::FRAC_PI_2).sin_cos();
        let target = [left * gain, right * gain];
        // A short attack is that of the sample itself
        let quick = first && !matches!(self.volume.stage, Stage::Delay | Stage::Attack);
        let mut sides = match self.sides {
            Some(sides) => sides,
            None if quick => target,
            None => [0.0; 2],
        };
        let change = [0, 1].map(|side| (target[side] - sides[side]) / samples);
        self.sides = Some(target);
        let reverb = (g[REVERB] as f32 / 1000.0 + controls.reverb * self.sends[0]).clamp(0.0, 1.0);
        let chorus = (g[CHORUS] as f32 / 1000.0 + controls.chorus * self.sends[1]).clamp(0.0, 1.0);

        // Nothing sounds yet, and the sample waits
        if self.volume.stage == Stage::Delay {
            return true;
        }
        let pcm = &self.region.pcm[..];
        let end = (self.region.loop_end as u64) << 32;
        let length = end.saturating_sub((self.region.loop_start as u64) << 32);
        for i in 0..BLOCK {
            if self.looping && self.position >= end {
                self.position -= length * ((self.position - end) / length + 1);
            }
            let at = (self.position >> 32) as usize;
            if at >= pcm.len() {
                return false;
            }
            let mut v = interpolate(pcm, at, (self.position as u32) as f32 / 4_294_967_296.0);
            self.position += step;
            if self.filter.on {
                v = self.filter.filter(v);
            }
            let frame = [v * sides[0], v * sides[1]];
            sides[0] += change[0];
            sides[1] += change[1];
            out.dry[i][0] += frame[0];
            out.dry[i][1] += frame[1];
            let mono = frame[0] + frame[1];
            out.reverb[i] += mono * reverb;
            out.chorus[i] += mono * chorus;
        }
        true
    }
}

/// Between two samples, on a curve through them that goes on smoothly
fn interpolate(pcm: &[i16], at: usize, part: f32) -> f32 {
    let [a, b, c, d] = if at > 0 && at + 2 < pcm.len() {
        [pcm[at - 1], pcm[at], pcm[at + 1], pcm[at + 2]].map(f32::from)
    } else {
        let read = |at: usize| pcm.get(at).map_or(0.0, |&v| v as f32);
        [
            read(at.wrapping_sub(1)),
            read(at),
            read(at + 1),
            read(at + 2),
        ]
    };
    let slope = (c - a) * 0.5;
    let x = b - c;
    let y = slope + x;
    let z = y + x + (d - b) * 0.5;
    ((z * part - (y + z)) * part + slope) * part + b
}

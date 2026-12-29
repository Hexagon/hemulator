//! The Starling-16's sound: four voices, each playing a square, pulse,
//! triangle, saw, sine or noise wave whose pitch can slide. A voice can also
//! play a tune from a list of notes, one note every few frames.

pub const SAMPLE_RATE: f64 = 44_100.0;
pub const VOICES: usize = 4;
/// Samples over which a note fades in and out, so it does not click
const EDGE: f64 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Wave {
    #[default]
    Square,
    Pulse,
    Triangle,
    Saw,
    Sine,
    Noise,
}

impl Wave {
    pub fn from_name(name: &str) -> Option<Wave> {
        Some(match name {
            "square" => Wave::Square,
            "pulse" => Wave::Pulse,
            "triangle" => Wave::Triangle,
            "saw" => Wave::Saw,
            "sine" => Wave::Sine,
            "noise" => Wave::Noise,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Default)]
struct Voice {
    wave: Wave,
    freq: f64,
    /// Change of the pitch, in Hz per sample
    slide: f64,
    volume: f64,
    /// Volume lost per sample
    fade: f64,
    length: f64,
    left: f64,
    phase: f64,
    noise: u32,
    noise_out: f64,
}

impl Voice {
    fn sample(&mut self) -> f64 {
        if self.left <= 0.0 || self.volume <= 0.0 {
            return 0.0;
        }
        let step = (self.freq / SAMPLE_RATE).clamp(0.0, 0.5);
        let p = self.phase;
        let out = match self.wave {
            Wave::Square => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            Wave::Pulse => {
                if p < 0.25 {
                    1.0
                } else {
                    -1.0
                }
            }
            Wave::Triangle => 4.0 * (p - 0.5).abs() - 1.0,
            Wave::Saw => 2.0 * p - 1.0,
            Wave::Sine => (p * std::f64::consts::TAU).sin(),
            Wave::Noise => self.noise_out,
        };
        self.phase += step;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            // A new random level once a period
            let mut n = self.noise.max(1);
            n ^= n << 13;
            n ^= n >> 17;
            n ^= n << 5;
            self.noise = n;
            self.noise_out = (n & 0xFFFF) as f64 / 32768.0 - 1.0;
        }
        if self.wave == Wave::Noise && step < 1.0 / 8.0 {
            // Noise changes several times per period for a hiss
            self.phase += step;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
        }
        let done = self.length - self.left;
        let edge = (done / EDGE).min(self.left / EDGE).min(1.0);
        self.left -= 1.0;
        self.freq = (self.freq + self.slide).max(1.0);
        let v = self.volume;
        self.volume = (self.volume - self.fade).max(0.0);
        out * v * edge
    }
}

/// A tune: notes (none for a rest) played one per step
#[derive(Debug, Clone)]
struct Track {
    notes: Vec<Note>,
    pos: usize,
    frames_per_step: u32,
    counter: u32,
    wave: Wave,
    volume: f64,
    looping: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Note {
    Rest,
    /// The note before goes on
    Hold,
    Play(f64),
}

#[derive(Debug, Clone, Default)]
pub struct Audio {
    voices: [Voice; VOICES],
    tracks: [Option<Track>; VOICES],
    /// The master volume, 0 to 1
    pub volume: f64,
}

/// The pitch of a note name such as C4, F#3 or Bb5; A4 is 440 Hz
pub fn note_frequency(name: &str) -> Option<f64> {
    let mut chars = name.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let mut semitone: i32 = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let octave_text = if let Some(r) = rest.strip_prefix('#') {
        semitone += 1;
        r
    } else if let Some(r) = rest.strip_prefix('b') {
        semitone -= 1;
        r
    } else {
        &rest
    };
    let octave: i32 = if octave_text.is_empty() {
        4
    } else {
        octave_text.parse().ok().filter(|o| (-1..=12).contains(o))?
    };
    let midi = (octave + 1) * 12 + semitone;
    Some(440.0 * 2f64.powf((midi - 69) as f64 / 12.0))
}

/// Parse a tune: note names, `.` for a rest and `-` to hold the note before,
/// separated by spaces
fn parse_notes(text: &str) -> Result<Vec<Note>, String> {
    text.split_whitespace()
        .map(|word| match word {
            "." => Ok(Note::Rest),
            "-" => Ok(Note::Hold),
            name => note_frequency(name)
                .map(Note::Play)
                .ok_or_else(|| format!("`{name}` is not a note (try C4, F#3, Bb5, . or -)")),
        })
        .collect()
}

impl Audio {
    pub fn new() -> Self {
        Self {
            volume: 1.0,
            ..Self::default()
        }
    }

    /// Play a sound on a voice: `seconds` long, the pitch moving to
    /// `end_freq` on the way, fading out if `fade`
    #[allow(clippy::too_many_arguments)]
    pub fn play(
        &mut self,
        voice: usize,
        wave: Wave,
        freq: f64,
        end_freq: f64,
        seconds: f64,
        volume: f64,
        fade: bool,
    ) {
        let Some(v) = self.voices.get_mut(voice) else {
            return;
        };
        let length = (seconds * SAMPLE_RATE).max(1.0);
        let volume = volume.clamp(0.0, 1.0);
        *v = Voice {
            wave,
            freq: freq.max(1.0),
            slide: (end_freq - freq) / length,
            volume,
            fade: if fade { volume / length } else { 0.0 },
            length,
            left: length,
            phase: 0.0,
            noise: v.noise.max(0x1234_5678),
            noise_out: 0.0,
        };
    }

    /// A sound effect by name
    pub fn effect(&mut self, voice: usize, name: &str) -> Result<(), String> {
        use Wave::*;
        let (wave, from, to, seconds, volume, fade) = match name {
            "jump" => (Square, 260.0, 720.0, 0.16, 0.35, true),
            "coin" => (Square, 990.0, 1980.0, 0.14, 0.3, true),
            "shoot" => (Saw, 1100.0, 180.0, 0.14, 0.3, true),
            "laser" => (Pulse, 1800.0, 300.0, 0.2, 0.3, true),
            "boom" => (Noise, 900.0, 60.0, 0.55, 0.6, true),
            "hit" => (Noise, 2500.0, 600.0, 0.12, 0.45, true),
            "blip" => (Square, 660.0, 660.0, 0.05, 0.3, false),
            "select" => (Triangle, 520.0, 1040.0, 0.1, 0.5, true),
            "powerup" => (Triangle, 300.0, 1400.0, 0.45, 0.5, false),
            "die" => (Square, 620.0, 70.0, 0.7, 0.4, true),
            "bounce" => (Sine, 440.0, 520.0, 0.07, 0.6, true),
            _ => {
                return Err(format!(
                    "there is no sound `{name}`; try jump, coin, shoot, laser, boom, hit, blip, \
                     select, powerup, die or bounce"
                ))
            }
        };
        self.play(voice, wave, from, to, seconds, volume, fade);
        Ok(())
    }

    /// Start a tune on a voice
    pub fn music(
        &mut self,
        voice: usize,
        notes: &str,
        frames_per_step: u32,
        wave: Wave,
        volume: f64,
        looping: bool,
    ) -> Result<(), String> {
        let notes = parse_notes(notes)?;
        if voice >= VOICES {
            return Err(format!("there are voices 0 to {}", VOICES - 1));
        }
        self.tracks[voice] = Some(Track {
            notes,
            pos: 0,
            frames_per_step: frames_per_step.max(1),
            counter: 0,
            wave,
            volume: volume.clamp(0.0, 1.0),
            looping,
        });
        Ok(())
    }

    pub fn stop(&mut self, voice: Option<usize>) {
        for i in 0..VOICES {
            if voice.is_none_or(|v| v == i) {
                self.tracks[i] = None;
                self.voices[i].left = 0.0;
            }
        }
    }

    /// Whether a voice plays a tune
    pub fn playing(&self, voice: usize) -> bool {
        self.tracks.get(voice).is_some_and(Option::is_some)
    }

    /// Move the tunes on by a frame
    pub fn frame(&mut self) {
        for i in 0..VOICES {
            let Some(track) = &mut self.tracks[i] else {
                continue;
            };
            if track.counter > 0 {
                track.counter -= 1;
                continue;
            }
            if track.pos >= track.notes.len() {
                if track.looping && !track.notes.is_empty() {
                    track.pos = 0;
                } else {
                    self.tracks[i] = None;
                    continue;
                }
            }
            let note = track.notes[track.pos];
            // How many steps the note lasts, with holds after it
            let held = track.notes[track.pos + 1..]
                .iter()
                .take_while(|n| **n == Note::Hold)
                .count();
            track.pos += 1;
            track.counter = track.frames_per_step - 1;
            let (wave, volume) = (track.wave, track.volume);
            let seconds = (track.frames_per_step as f64 * (held + 1) as f64 / 60.0) * 0.92;
            match note {
                Note::Play(freq) => self.play(i, wave, freq, freq, seconds, volume, false),
                Note::Rest => self.voices[i].left = 0.0,
                Note::Hold => {}
            }
        }
    }

    /// The next `count` samples
    pub fn samples(&mut self, count: usize) -> Vec<i16> {
        (0..count)
            .map(|_| {
                let mix: f64 = self.voices.iter_mut().map(Voice::sample).sum();
                (mix * 0.3 * self.volume * 32767.0).clamp(-32768.0, 32767.0) as i16
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_have_their_pitch() {
        assert!((note_frequency("A4").unwrap() - 440.0).abs() < 1e-9);
        assert!((note_frequency("A5").unwrap() - 880.0).abs() < 1e-9);
        assert!((note_frequency("C#4").unwrap() - note_frequency("Db4").unwrap()).abs() < 1e-9);
        assert!(note_frequency("H2").is_none());
    }

    #[test]
    fn a_tune_plays_and_ends() {
        let mut audio = Audio::new();
        audio
            .music(0, "C4 - . E4", 2, Wave::Square, 0.5, false)
            .unwrap();
        audio.frame();
        let loud = audio.samples(200).iter().any(|&s| s != 0);
        assert!(loud);
        for _ in 0..20 {
            audio.frame();
        }
        assert!(!audio.playing(0));
        assert!(audio
            .music(0, "C4 X9", 2, Wave::Square, 0.5, false)
            .is_err());
    }
}

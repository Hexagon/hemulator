//! A synthesizer for General MIDI with 16 channels
//!
//! The channels have the controllers of General MIDI level 1, and those of level
//! 2 that music for games uses: bank select, both effects, sostenuto, and master
//! volume. Channel 10 plays drums. What Roland's GS adds is in `gs.rs`.
//!
//! Not implemented: portamento, mono mode, the soft pedal, the parameters of
//! Yamaha's XG, and the modulators of a SoundFont.
//!
//! References: MIDI Manufacturers Association, General MIDI System Level 1
//! (1991) and MIDI 1.0 Detailed Specification; Roland SC-55mkII owner's manual.

mod gs;

use super::effects::{Chorus, Reverb};
use super::soundfont::SoundFont;
use super::voice::{Buses, Controls, Voice, BLOCK};
use super::{Message, Parser};
use std::sync::Arc;

/// Stereo frames per second
pub const SAMPLE_RATE: u32 = 44_100;

/// Voices at the same time. General MIDI asks for 24, and a note can take more
/// than one.
const VOICES: usize = 96;
/// The bank of a SoundFont that has the drum kits
const DRUMS: u16 = 128;
/// So that music with many instruments has room
const GAIN: f32 = 0.4;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Channel {
    drums: bool,
    bank: u8,
    program: u8,
    volume: u8,
    expression: u8,
    pan: u8,
    modulation: u8,
    pressure: u8,
    reverb: u8,
    chorus: u8,
    sustain: bool,
    sostenuto: bool,
    /// -8192 to 8191
    bend: i16,
    /// The registered parameter that data entry sets
    parameter: [u8; 2],
    /// How far the wheel goes: semitones and cents
    bend_range: [u8; 2],
    /// 14 bits, 2000h in the middle
    fine_tune: [u8; 2],
    coarse_tune: u8,
    #[serde(default)]
    gs: gs::Part,
}

impl Channel {
    const NO_PARAMETER: [u8; 2] = [0x7F; 2];

    fn new(number: usize) -> Self {
        Self {
            drums: number == 9,
            bank: 0,
            program: 0,
            volume: 100,
            expression: 127,
            pan: 64,
            modulation: 0,
            pressure: 0,
            reverb: 40,
            chorus: 0,
            sustain: false,
            sostenuto: false,
            bend: 0,
            parameter: Self::NO_PARAMETER,
            bend_range: [2, 0],
            fine_tune: [0x40, 0],
            coarse_tune: 0x40,
            gs: gs::Part::default(),
        }
    }

    /// Volume, program, pan and effects stay as they are
    fn reset_controllers(&mut self) {
        self.expression = 127;
        self.modulation = 0;
        self.pressure = 0;
        self.sustain = false;
        self.sostenuto = false;
        self.bend = 0;
        self.parameter = Self::NO_PARAMETER;
        self.gs.choose_none();
    }

    fn choose_program(&mut self, v: u8) {
        self.program = v;
        if self.drums {
            self.gs.new_kit();
        }
    }

    fn data_entry(&mut self, byte: usize, v: u8) {
        match (self.parameter, byte) {
            ([0, 0], _) => self.bend_range[byte] = v,
            ([0, 1], _) => self.fine_tune[byte] = v,
            ([0, 2], 0) => self.coarse_tune = v,
            _ => {}
        }
    }

    fn controls(&self) -> Controls {
        let part = |v: u8| v as f32 / 127.0;
        let range = self.bend_range[0] as f32 * 100.0 + self.bend_range[1] as f32;
        let mut cents = self.bend as f32 / 8192.0 * range;
        if !self.drums {
            let fine = (self.fine_tune[0] as i32) << 7 | self.fine_tune[1] as i32;
            cents += (fine - 0x2000) as f32 / 81.92;
            cents += (self.coarse_tune as f32 - 64.0) * 100.0;
            cents += self.gs.cents();
        }
        Controls {
            cents,
            gain: (part(self.volume) * part(self.expression)).powi(2),
            pan: (self.pan as f32 - 64.0) / 64.0 * 500.0,
            vibrato: part(self.modulation) * self.gs.wheel_depth()
                + part(self.pressure) * 50.0
                + self.gs.vibrato(),
            vibrato_rate: self.gs.vibrato_rate(),
            cutoff: self.gs.cutoff(),
            resonance: self.gs.resonance(),
            reverb: part(self.reverb) * 0.2,
            chorus: part(self.chorus) * 0.2,
        }
    }
}

/// The synthesizer. Give it bytes with [`write`](Self::write) and get sound with
/// [`sample`](Self::sample).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Synth {
    /// Not saved: [`Synth::restore`] gives a loaded state its bank
    #[serde(skip)]
    font: Arc<SoundFont>,
    parser: Parser,
    channels: [Channel; 16],
    master: f32,
    #[serde(default)]
    gs: gs::Master,
    /// For notes that sound from a random side
    #[serde(default)]
    random: u32,
    voices: Vec<Voice>,
    reverb: Reverb,
    chorus: Chorus,
    #[serde(with = "crate::serde_state::f32_bits2")]
    block: [[f32; 2]; BLOCK],
    at: usize,
    /// Blocks until the reverb has faded away
    tail: usize,
}

impl Synth {
    pub fn new(font: Arc<SoundFont>) -> Self {
        Self {
            font,
            parser: Parser::default(),
            channels: std::array::from_fn(Channel::new),
            master: 1.0,
            gs: gs::Master::default(),
            random: 0,
            voices: Vec::with_capacity(VOICES),
            reverb: Reverb::new(),
            chorus: Chorus::new(),
            block: [[0.0; 2]; BLOCK],
            at: BLOCK,
            tail: 0,
        }
    }

    /// The next byte on the cable
    pub fn write(&mut self, v: u8) {
        match self.parser.write(v) {
            Some(Message::Channel(status, data)) => self.channel_message(status, data),
            Some(Message::Exclusive(data)) => self.exclusive(&data),
            Some(Message::Reset) => self.reset(),
            None => {}
        }
    }

    /// All channels as after power on; notes fade out
    pub fn reset(&mut self) {
        self.voices.iter_mut().for_each(Voice::stop);
        self.channels = std::array::from_fn(Channel::new);
        self.master = 1.0;
        self.gs = gs::Master::default();
        self.reverb.reset();
        self.chorus.reset();
    }

    /// Voices that sound now
    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// The next stereo frame, with 1.0 for the loudest
    pub fn sample(&mut self) -> [f32; 2] {
        if self.at == BLOCK {
            self.at = 0;
            self.render();
        }
        self.at += 1;
        self.block[self.at - 1]
    }

    fn render(&mut self) {
        self.block = [[0.0; 2]; BLOCK];
        if !self.voices.is_empty() {
            self.tail = (self.reverb.tail() * SAMPLE_RATE as f32) as usize / BLOCK;
        } else if self.tail == 0 {
            return;
        } else {
            self.tail -= 1;
        }
        let mut reverb = [0.0; BLOCK];
        let mut chorus = [0.0; BLOCK];
        let mut buses = Buses {
            dry: &mut self.block,
            reverb: &mut reverb,
            chorus: &mut chorus,
        };
        let gain = GAIN * self.master;
        let controls = self.channels.each_ref().map(|channel| {
            let controls = channel.controls();
            let tune = if channel.drums { 0.0 } else { self.gs.cents() };
            Controls {
                cents: controls.cents + tune,
                pan: controls.pan + self.gs.pan,
                gain: controls.gain * gain,
                ..controls
            }
        });
        self.voices
            .retain_mut(|voice| voice.render(&controls[voice.channel as usize], &mut buses));
        self.chorus.add(&chorus, &mut self.block, &mut reverb);
        self.reverb.add(&reverb, &mut self.block);
    }

    fn channel_message(&mut self, status: u8, data: [u8; 2]) {
        for number in 0..16 {
            let part = &self.channels[number as usize].gs;
            if part.listens_to(number, status & 0xF) {
                self.part_message(number, status >> 4, data);
            }
        }
    }

    fn part_message(&mut self, number: u8, kind: u8, [first, second]: [u8; 2]) {
        let channel = &mut self.channels[number as usize];
        match kind {
            0x9 if second > 0 => self.note_on(number, first, second),
            0x8 | 0x9 => self.note_off(number, first),
            0xB => self.control(number, first, second),
            0xC => channel.choose_program(first),
            0xD => channel.pressure = first,
            0xE => channel.bend = ((second as i16) << 7 | first as i16) - 0x2000,
            // Pressure of a single key
            _ => {}
        }
    }

    /// Bank and program of the SoundFont, the nearest there is
    fn preset(&self, channel: &Channel) -> (u16, u16) {
        let program = channel.program as u16;
        let choices = if channel.drums {
            // Variants of a kit come after it
            [(DRUMS, program), (DRUMS, program & !7), (DRUMS, 0)]
        } else {
            [(channel.bank as u16, program), (0, program), (0, 0)]
        };
        choices
            .into_iter()
            .find(|&(bank, program)| self.font.has_preset(bank, program))
            .unwrap_or_default()
    }

    /// Give a synthesizer from a save state the bank that it played from. A
    /// note whose samples are not in this bank ends.
    pub fn restore(&mut self, font: Arc<SoundFont>) {
        self.voices.retain_mut(|voice| voice.find_samples(&font));
        self.font = font;
    }

    /// The bank that is played from
    pub fn font(&self) -> &Arc<SoundFont> {
        &self.font
    }

    fn note_on(&mut self, number: u8, key: u8, velocity: u8) {
        let channel = &self.channels[number as usize];
        let Some(velocity) = channel.gs.velocity(key, velocity) else {
            return;
        };
        // Steps of the golden ratio spread well
        self.random = self.random.wrapping_add(0x9E37_79B9);
        let tone = channel.gs.tone(channel.drums, key, self.random >> 16);
        let (bank, program) = self.preset(channel);
        // The same string is struck again
        for voice in &mut self.voices {
            if voice.channel == number && voice.key == key && !voice.is_released() {
                voice.release();
            }
        }
        let regions = self.font.regions(bank, program, key, velocity);
        let new: Vec<_> = regions
            .into_iter()
            .map(|region| Voice::new(number, key, velocity, region, &tone))
            .collect();
        // Such as an open hi-hat, which ends when it is closed
        for voice in &mut self.voices {
            let class = voice.exclusive_class();
            if class != 0
                && voice.channel == number
                && new.iter().any(|v| v.exclusive_class() == class)
            {
                voice.stop();
            }
        }
        for voice in new {
            if self.voices.len() == VOICES {
                self.steal();
            }
            self.voices.push(voice);
        }
    }

    /// Make room for a voice: the weakest one that is released, or the weakest
    fn steal(&mut self) {
        let rank = |v: &Voice| (!v.is_released(), v.loudness());
        let weakest = (0..self.voices.len()).min_by(|&a, &b| {
            let (a, b) = (rank(&self.voices[a]), rank(&self.voices[b]));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
        if let Some(weakest) = weakest {
            self.voices.remove(weakest);
        }
    }

    fn note_off(&mut self, number: u8, key: u8) {
        for voice in &mut self.voices {
            if voice.channel == number && voice.key == key {
                voice.held = false;
            }
        }
        self.release_keys(number);
    }

    /// End the notes that neither a key nor a pedal holds
    fn release_keys(&mut self, number: u8) {
        if self.channels[number as usize].sustain {
            return;
        }
        for voice in &mut self.voices {
            if voice.channel == number && !voice.held && !voice.caught {
                voice.release();
            }
        }
    }

    fn control(&mut self, number: u8, controller: u8, v: u8) {
        let channel = &mut self.channels[number as usize];
        let on = v >= 64;
        match controller {
            0 => channel.bank = v,
            1 => channel.modulation = v,
            6 => {
                channel.data_entry(0, v);
                channel.gs.data_entry(v);
            }
            38 => channel.data_entry(1, v),
            7 => channel.volume = v,
            10 => {
                channel.pan = v;
                channel.gs.place(false);
            }
            11 => channel.expression = v,
            64 => {
                channel.sustain = on;
                self.release_keys(number);
            }
            66 => {
                let pressed = on && !channel.sostenuto;
                channel.sostenuto = on;
                for voice in &mut self.voices {
                    if voice.channel == number {
                        voice.caught = on && (voice.caught || pressed && voice.held);
                    }
                }
                self.release_keys(number);
            }
            91 => channel.reverb = v,
            93 => channel.chorus = v,
            // A parameter that is not registered: data entry is for that one
            98 | 99 => {
                channel.parameter = Channel::NO_PARAMETER;
                if !self.gs.only_general {
                    channel.gs.choose(99 - controller as usize, v);
                }
            }
            100 | 101 => {
                channel.parameter[101 - controller as usize] = v;
                channel.gs.choose_none();
            }
            120 => {
                let voices = self.voices.iter_mut();
                voices
                    .filter(|voice| voice.channel == number)
                    .for_each(Voice::stop);
            }
            121 => {
                channel.reset_controllers();
                for voice in &mut self.voices {
                    voice.caught &= voice.channel != number;
                }
                self.release_keys(number);
            }
            // All notes off, also from a change of mode
            123..=127 => {
                for voice in &mut self.voices {
                    voice.held &= voice.channel != number;
                }
                self.release_keys(number);
            }
            _ => {}
        }
    }

    fn exclusive(&mut self, data: &[u8]) {
        match *data {
            // General MIDI on, level 1 or 2, or off
            [0x7E, _, 9, mode @ 1..=3] => {
                self.reset();
                self.gs.only_general = mode != 2;
            }
            // XG on
            [0x43, _, 0x4C, 0, 0, 0x7E, 0] => self.reset(),
            // Master volume
            [0x7F, _, 4, 1, _, high] => self.master = (high as f32 / 127.0).powi(2),
            // Data set for model 42h, the Sound Canvas
            [0x41, _, 0x42, 0x12, ref message @ ..] => self.gs_data(message),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::soundfont::{build, generator};
    use super::*;

    /// A sine wave of 441 Hz as key 69
    fn sine() -> Vec<i16> {
        let wave = |i| (i as f32 / 100.0 * std::f32::consts::TAU).sin() * 20_000.0;
        (0..310).map(|i| wave(i) as i16).collect()
    }

    pub(super) fn synth_with(settings: &[(usize, i16)], presets: &[(u16, u16)]) -> Synth {
        let mut zone = settings.to_vec();
        zone.extend([(generator::SAMPLE_MODES, 1), (generator::SAMPLE, 0)]);
        let wave = build::Wave {
            pcm: &sine(),
            loops: (100, 300),
            key: 69,
        };
        let file = build::bank(presets, &[], &[&zone], &[wave]);
        Synth::new(Arc::new(SoundFont::new(file, None).unwrap()))
    }

    pub(super) fn synth(settings: &[(usize, i16)]) -> Synth {
        let mut synth = synth_with(settings, &[(0, 0), (128, 0)]);
        // Without reverb
        for channel in 0xB0..=0xBF {
            send(&mut synth, &[channel, 91, 0]);
        }
        synth
    }

    pub(super) fn send(synth: &mut Synth, bytes: &[u8]) {
        bytes.iter().for_each(|&v| synth.write(v));
    }

    pub(super) fn play(synth: &mut Synth, seconds: f32) -> Vec<[f32; 2]> {
        let count = (seconds * SAMPLE_RATE as f32) as usize;
        (0..count).map(|_| synth.sample()).collect()
    }

    pub(super) fn peak(sound: &[[f32; 2]], side: usize) -> f32 {
        sound.iter().map(|f| f[side].abs()).fold(0.0, f32::max)
    }

    /// From the times that the wave goes up through zero
    pub(super) fn pitch(sound: &[[f32; 2]]) -> f32 {
        let ups: Vec<_> = (1..sound.len())
            .filter(|&i| sound[i - 1][0] < 0.0 && sound[i][0] >= 0.0)
            .collect();
        let (first, last) = (ups[0], ups[ups.len() - 1]);
        (ups.len() - 1) as f32 * SAMPLE_RATE as f32 / (last - first) as f32
    }

    pub(super) fn assert_near(v: f32, expected: f32, part: f32) {
        assert!((v / expected - 1.0).abs() < part, "{v}, not {expected}");
    }

    /// The bank is not in a save state: the notes find their samples again
    #[test]
    fn a_saved_synthesizer_plays_on() {
        let mut synth = synth_with(&[], &[(0, 0), (128, 0)]);
        send(
            &mut synth,
            &[0xC1, 0, 0x91, 69, 100, 0x91, 60, 90, 0xB1, 1, 60],
        );
        play(&mut synth, 0.1);
        let state = serde_json::to_string(&synth).unwrap();
        let mut loaded: Synth = serde_json::from_str(&state).unwrap();
        loaded.restore(synth.font().clone());
        assert_eq!(serde_json::to_string(&loaded).unwrap(), state);
        for synth in [&mut synth, &mut loaded] {
            send(synth, &[0x81, 60, 0, 0x91, 72, 80]);
        }
        let (sound, same) = (play(&mut synth, 0.5), play(&mut loaded, 0.5));
        assert!(peak(&sound, 0) > 0.01);
        assert!(sound == same);

        // With another bank, the notes that it has no samples for end
        let mut loaded: Synth = serde_json::from_str(&state).unwrap();
        loaded.restore(Arc::new(SoundFont::default()));
        assert!(loaded.voices.is_empty());
    }

    #[test]
    fn a_note_has_its_pitch_until_it_is_released() {
        let mut synth = synth(&[]);
        send(&mut synth, &[0x90, 69, 127]);
        assert_near(pitch(&play(&mut synth, 0.5)), 441.0, 0.002);
        send(&mut synth, &[0x90, 69, 0]);
        play(&mut synth, 0.1);
        assert_eq!(synth.voice_count(), 0);
        assert_eq!(peak(&play(&mut synth, 0.1), 0), 0.0);
        send(&mut synth, &[0x90, 81, 127]);
        assert_near(pitch(&play(&mut synth, 0.5)), 882.0, 0.002);
    }

    #[test]
    fn the_wheel_and_tuning_change_the_pitch() {
        let mut synth = synth(&[]);
        send(&mut synth, &[0x90, 69, 127, 0xE0, 0, 0]);
        let down = 441.0 / 2f32.powf(2.0 / 12.0);
        assert_near(pitch(&play(&mut synth, 0.5)), down, 0.002);
        // A range of an octave
        send(&mut synth, &[0xB0, 101, 0, 100, 0, 6, 12]);
        assert_near(pitch(&play(&mut synth, 0.5)), 220.5, 0.002);
        // One semitone up with the middle of the wheel. An NRPN is not the RPN.
        send(&mut synth, &[0xE0, 0, 64, 0xB0, 101, 0, 100, 2, 6, 65]);
        send(&mut synth, &[0xB0, 99, 1, 98, 8, 6, 100]);
        let up = 441.0 * 2f32.powf(1.0 / 12.0);
        assert_near(pitch(&play(&mut synth, 0.5)), up, 0.002);
    }

    #[test]
    fn volume_and_pan() {
        let mut synth = synth(&[]);
        send(&mut synth, &[0xB0, 7, 127, 0x90, 69, 127]);
        let full = peak(&play(&mut synth, 0.1), 0);
        let expected = 20_000.0 / 32_768.0 * GAIN * std::f32::consts::FRAC_1_SQRT_2;
        assert_near(full, expected, 0.01);
        // 12 dB less for half of a controller
        for message in [
            &[0xB0, 7, 64][..],
            &[0xB0, 7, 127, 11, 64],
            &[0xB0, 11, 127, 0xF0, 0x7F, 0x7F, 4, 1, 0, 64, 0xF7],
        ] {
            send(&mut synth, message);
            play(&mut synth, 0.01);
            assert_near(peak(&play(&mut synth, 0.1), 0), full / 3.94, 0.01);
        }
        send(&mut synth, &[0xF0, 0x7F, 0x7F, 4, 1, 0, 127, 0xF7]);
        send(&mut synth, &[0xB0, 10, 0]);
        play(&mut synth, 0.01);
        let left = play(&mut synth, 0.1);
        assert_near(peak(&left, 0), full * std::f32::consts::SQRT_2, 0.01);
        assert!(peak(&left, 1) < 0.001);
    }

    #[test]
    fn pedals_hold_notes() {
        let mut synth = synth(&[]);
        send(&mut synth, &[0xB0, 64, 127, 0x90, 60, 100, 60, 0]);
        play(&mut synth, 0.2);
        assert_eq!(synth.voice_count(), 1);
        send(&mut synth, &[0xB0, 64, 0]);
        play(&mut synth, 0.2);
        assert_eq!(synth.voice_count(), 0);
        // Sostenuto only holds the keys that are down
        send(&mut synth, &[0x90, 60, 100, 0xB0, 66, 127]);
        send(&mut synth, &[0x90, 64, 100, 64, 0, 60, 0]);
        play(&mut synth, 0.2);
        assert_eq!(synth.voice_count(), 1);
        send(&mut synth, &[0xB0, 66, 0]);
        play(&mut synth, 0.2);
        assert_eq!(synth.voice_count(), 0);
        send(&mut synth, &[0x90, 60, 100, 64, 100, 0xB0, 123, 0]);
        play(&mut synth, 0.2);
        assert_eq!(synth.voice_count(), 0);
    }

    #[test]
    fn the_envelope_follows_its_times() {
        // Attack of a second, decay of 100 dB in a second down to -40 dB
        let mut synth = synth(&[
            (generator::VOL_ENV + 1, 0),
            (generator::VOL_ENV + 3, 0),
            (generator::VOL_ENV + 4, 400),
        ]);
        send(&mut synth, &[0xB0, 7, 127, 0x90, 69, 127]);
        let sound = play(&mut synth, 2.0);
        let around = |seconds: f32| {
            let at = (seconds * SAMPLE_RATE as f32) as usize;
            peak(&sound[at - 100..at + 100], 0)
        };
        let full = around(1.0);
        assert_near(around(0.5), full / 2.0, 0.02);
        assert_near(around(1.2), full / 10.0, 0.05);
        assert_near(around(1.8), full / 100.0, 0.05);
    }

    #[test]
    fn the_filter_takes_high_tones() {
        // 441 Hz is two octaves above the cutoff: 24 dB
        let cutoff = (1200.0 * (110.25f32 / 8.1758).log2()) as i16;
        let mut plain = synth(&[]);
        let mut filtered = synth(&[(generator::FILTER_CUTOFF, cutoff)]);
        let [plain, filtered] = [&mut plain, &mut filtered].map(|synth| {
            send(synth, &[0x90, 69, 127]);
            play(synth, 0.2);
            peak(&play(synth, 0.1), 0)
        });
        assert_near(plain / filtered, 16.0, 0.1);
    }

    #[test]
    fn channels_choose_melody_or_drums() {
        let mut synth = synth_with(&[], &[(0, 5), (128, 8), (128, 0)]);
        let preset = |synth: &Synth, channel: usize| synth.preset(&synth.channels[channel]);
        send(&mut synth, &[0xC0, 5, 0xB0, 0, 3, 0xC9, 12]);
        assert_eq!(preset(&synth, 0), (0, 5));
        assert_eq!(preset(&synth, 9), (128, 8));
        send(&mut synth, &[0xC9, 40]);
        assert_eq!(preset(&synth, 9), (128, 0));
        // GS: part 1 plays drums, until the reset
        let mut message = vec![
            0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x15, 2, 0x18, 0xF7,
        ];
        send(&mut synth, &message);
        assert!(synth.channels[0].drums);
        message[6..10].copy_from_slice(&[0, 0x7F, 0, 0x41]);
        send(&mut synth, &message);
        assert!(!synth.channels[0].drums);
        assert_eq!(synth.channels[0].program, 0);
    }

    #[test]
    fn voices_are_limited_and_end_each_other() {
        let mut synth = synth(&[]);
        for channel in 0..2 {
            for key in 0..60 {
                send(&mut synth, &[0x90 | channel, key, 100]);
            }
        }
        assert_eq!(synth.voice_count(), VOICES);
        send(&mut synth, &[0xFF]);
        play(&mut synth, 0.1);
        assert_eq!(synth.voice_count(), 0);
        let mut hats = self::synth(&[(generator::EXCLUSIVE_CLASS, 1)]);
        send(&mut hats, &[0x99, 46, 100, 42, 100]);
        play(&mut hats, 0.1);
        assert_eq!(hats.voice_count(), 1);
    }

    #[test]
    fn reverb_goes_on_after_the_note_and_ends() {
        let mut synth = synth(&[]);
        send(&mut synth, &[0xB0, 91, 127, 0x90, 69, 127]);
        play(&mut synth, 0.5);
        send(&mut synth, &[0x90, 69, 0]);
        play(&mut synth, 0.1);
        let after = peak(&play(&mut synth, 0.1), 0);
        assert!(after > 0.001, "{after}");
        let later = peak(&play(&mut synth, 4.7), 0);
        assert!(later <= after);
        // No step where it is turned off
        let last = peak(&play(&mut synth, 0.05), 0);
        assert!(last < 1e-4, "{last}");
        play(&mut synth, 0.2);
        assert_eq!(peak(&play(&mut synth, 0.1), 0), 0.0);
    }
}

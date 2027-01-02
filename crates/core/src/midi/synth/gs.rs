//! Roland's GS: what music for the Sound Canvas sets beyond General MIDI
//!
//! It comes as parameters that are not registered (NRPN), and as exclusive
//! messages that write to addresses. Roland gives the addresses, ranges and
//! defaults, but for most sounds only "-64 to +63" and no unit. What a step does
//! here is our own choice, and the constants say so.
//!
//! Not implemented: the addresses of the drums (their NRPNs are), the switches
//! for what a part receives, insertion effects, the equalizer and the delay of
//! later models, and all controllers but the wheels.
//!
//! Reference: Roland SC-88Pro owner's manual, MIDI implementation.

use super::{Channel, Synth};
use crate::midi::voice::Tone;

/// Nothing is chosen for data entry
const NONE: [u8; 2] = [0x7F; 2];
/// The tone settings by their place in `Part::tone`, which is the order of the
/// addresses, and the numbers of their parameters
const TONE_PARAMETERS: [u8; 8] = [0x08, 0x09, 0x20, 0x21, 0x63, 0x64, 0x66, 0x0A];

/// What music changed for one key of a drum kit
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Drum {
    key: u8,
    /// Semitones
    pitch: i8,
    level: Option<u8>,
    /// 0 and 1 are a new place for each note
    pan: Option<u8>,
    reverb: Option<u8>,
    chorus: Option<u8>,
}

/// What GS adds to a channel
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Part {
    /// The MIDI channel it listens to: its own if none, and 10h is no channel
    receives: Option<u8>,
    parameter: [u8; 2],
    /// Vibrato rate and depth, cutoff, resonance, attack, decay, release, and
    /// the delay of the vibrato: -64 to 63
    tone: [i8; 8],
    /// Semitones
    key_shift: i8,
    velocity_depth: u8,
    velocity_offset: u8,
    keys: [u8; 2],
    /// Cents for each of the twelve keys, from C
    scale: [i8; 12],
    /// Vibrato from the modulation wheel
    wheel: u8,
    random_pan: bool,
    drums: Vec<Drum>,
}

impl Default for Part {
    fn default() -> Self {
        Self {
            receives: None,
            parameter: NONE,
            tone: [0; 8],
            key_shift: 0,
            velocity_depth: 64,
            velocity_offset: 64,
            keys: [0, 127],
            scale: [0; 12],
            wheel: 10,
            random_pan: false,
            drums: Vec::new(),
        }
    }
}

fn signed(v: u8) -> i8 {
    v as i8 - 64
}

impl Part {
    pub fn listens_to(&self, own: u8, channel: u8) -> bool {
        self.receives.unwrap_or(own) == channel
    }

    /// Data entry is for this parameter now, or for none
    pub fn choose(&mut self, byte: usize, v: u8) {
        self.parameter[byte] = v;
    }

    pub fn choose_none(&mut self) {
        self.parameter = NONE;
    }

    pub fn place(&mut self, random: bool) {
        self.random_pan = random;
    }

    /// Another kit starts without changes
    pub fn new_kit(&mut self) {
        self.drums.clear();
    }

    pub fn data_entry(&mut self, v: u8) {
        let [kind, number] = self.parameter;
        if kind == 1 {
            if let Some(at) = TONE_PARAMETERS.iter().position(|&p| p == number) {
                self.tone[at] = signed(v);
            }
            return;
        }
        if !matches!(kind, 0x18 | 0x1A | 0x1C | 0x1D | 0x1E) || number == 0x7F {
            return;
        }
        let at = self
            .drums
            .iter()
            .position(|drum| drum.key == number)
            .unwrap_or_else(|| {
                self.drums.push(Drum {
                    key: number,
                    ..Drum::default()
                });
                self.drums.len() - 1
            });
        let drum = &mut self.drums[at];
        match kind {
            0x18 => drum.pitch = signed(v),
            0x1A => drum.level = Some(v),
            0x1C => drum.pan = Some(v),
            0x1D => drum.reverb = Some(v),
            _ => drum.chorus = Some(v),
        }
    }

    /// Cents that the whole part is shifted by
    pub fn cents(&self) -> f32 {
        self.key_shift as f32 * 100.0
    }

    /// Cents of vibrato with the wheel at the top
    pub fn wheel_depth(&self) -> f32 {
        self.wheel as f32 / 127.0 * 600.0
    }

    /// More or less vibrato, in cents. Own choice: up to what the wheel adds
    pub fn vibrato(&self) -> f32 {
        self.tone[1] as f32 * 0.75
    }

    /// Own choice: up to twice as fast, or half
    pub fn vibrato_rate(&self) -> f32 {
        2f32.powf(self.tone[0] as f32 / 64.0)
    }

    /// Cents. Own choice: four octaves up and down
    pub fn cutoff(&self) -> f32 {
        self.tone[2] as f32 * 75.0
    }

    /// Tenths of dB. Own choice: up to 19 dB
    pub fn resonance(&self) -> i32 {
        self.tone[3] as i32 * 3
    }

    /// The velocity that the sound gets, or none for a key out of range
    pub fn velocity(&self, key: u8, velocity: u8) -> Option<u8> {
        if !(self.keys[0]..=self.keys[1]).contains(&key) {
            return None;
        }
        let v = velocity as i32 * self.velocity_depth as i32 / 64;
        let v = v + (self.velocity_offset as i32 - 64) * 2;
        Some(v.clamp(1, 127) as u8)
    }

    /// What a new note takes along. `random` is any number.
    pub fn tone(&self, drums: bool, key: u8, random: u32) -> Tone {
        let place = |v: u8| (v as f32 - 64.0) / 64.0 * 500.0;
        let random_place = (random % 1001) as f32 - 500.0;
        let mut tone = Tone {
            attack: self.tone[4],
            decay: self.tone[5],
            release: self.tone[6],
            vibrato_delay: self.tone[7],
            pan: self.random_pan.then_some(random_place),
            ..Tone::default()
        };
        if !drums {
            tone.cents = self.scale[key as usize % 12] as f32;
        } else if let Some(drum) = self.drums.iter().find(|drum| drum.key == key) {
            let part = |v: Option<u8>| v.map_or(1.0, |v| v as f32 / 127.0);
            tone.cents = drum.pitch as f32 * 100.0;
            tone.gain = part(drum.level).powi(2);
            tone.reverb = part(drum.reverb);
            tone.chorus = part(drum.chorus);
            tone.pan = match drum.pan {
                Some(0 | 1) => Some(random_place),
                Some(v) => Some(place(v)),
                None => tone.pan,
            };
        }
        tone
    }
}

/// What GS sets for all channels
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Master {
    /// Tenths of cents from 400h, four bits in each
    tune: [u8; 4],
    key_shift: i8,
    /// -500 to 500
    pub pan: f32,
    /// General MIDI was turned on, and NRPNs do nothing
    pub only_general: bool,
}

impl Default for Master {
    fn default() -> Self {
        Self {
            tune: [0, 4, 0, 0],
            key_shift: 0,
            pan: 0.0,
            only_general: false,
        }
    }
}

impl Master {
    pub fn cents(&self) -> f32 {
        let tune = self
            .tune
            .iter()
            .fold(0, |sum, &v| sum << 4 | v as i32 & 0xF);
        (tune.clamp(0x18, 0x7E8) - 0x400) as f32 / 10.0 + self.key_shift as f32 * 100.0
    }
}

impl Synth {
    /// A data set for the Sound Canvas (model 42h): the address, data for it and
    /// the addresses after it, and a checksum
    pub(super) fn gs_data(&mut self, message: &[u8]) {
        let sum = message.iter().fold(0u8, |sum, &v| sum.wrapping_add(v));
        if message.len() < 5 || sum & 0x7F != 0 {
            return;
        }
        let (address, data) = message[..message.len() - 1].split_at(3);
        for (i, &v) in data.iter().enumerate() {
            let low = address[2] as usize + i;
            if low > 0x7F {
                return;
            }
            self.gs_write([address[0], address[1], low as u8], v);
        }
    }

    fn gs_write(&mut self, address: [u8; 3], v: u8) {
        match address {
            // GS on, and the mode of the SC-88
            [0 | 0x40, 0, 0x7F] => self.reset(),
            [0x40, 0, at @ 0..=3] => self.gs.tune[at as usize] = v,
            [0x40, 0, 4] => self.master = (v as f32 / 127.0).powi(2),
            [0x40, 0, 5] => self.gs.key_shift = signed(v).clamp(-24, 24),
            [0x40, 0, 6] => self.gs.pan = (v.max(1) as f32 - 64.0) / 64.0 * 500.0,
            [0x40, 1, at @ 0x30..=0x35] => self.reverb.set(at - 0x30, v),
            [0x40, 1, at @ 0x38..=0x3F] => self.chorus.set(at - 0x38, v),
            [0x40, block @ 0x10..=0x2F, at] => {
                // The blocks start with part 10, which has the drums
                let number = match block & 0xF {
                    0 => 9,
                    block @ 1..=9 => block - 1,
                    block => block,
                };
                let channel = &mut self.channels[number as usize];
                if block < 0x20 {
                    channel.gs_part(at, v);
                } else {
                    channel.gs_controller(at, v);
                }
            }
            _ => {}
        }
    }
}

impl Channel {
    fn gs_part(&mut self, at: u8, v: u8) {
        let gs = &mut self.gs;
        match at {
            0 => self.bank = v,
            1 => self.choose_program(v),
            2 => gs.receives = Some(v.min(0x10)),
            0x15 => {
                self.drums = v != 0;
                gs.new_kit();
            }
            0x16 => gs.key_shift = signed(v).clamp(-24, 24),
            0x19 => self.volume = v,
            0x1A => gs.velocity_depth = v,
            0x1B => gs.velocity_offset = v,
            0x1C => {
                gs.random_pan = v == 0;
                self.pan = if v == 0 { 64 } else { v };
            }
            0x1D => gs.keys[0] = v,
            0x1E => gs.keys[1] = v,
            0x21 => self.chorus = v,
            0x22 => self.reverb = v,
            0x30..=0x37 => gs.tone[at as usize - 0x30] = signed(v),
            0x40..=0x4B => gs.scale[at as usize - 0x40] = signed(v),
            _ => {}
        }
    }

    fn gs_controller(&mut self, at: u8, v: u8) {
        match at {
            4 => self.gs.wheel = v,
            0x10 => self.bend_range = [signed(v).clamp(0, 24) as u8, 0],
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_near, peak, pitch, play, send, synth};
    use super::*;
    use crate::midi::soundfont::generator;

    /// A data set with a good checksum
    fn set(synth: &mut Synth, address: [u8; 3], data: &[u8]) {
        let mut message = address.to_vec();
        message.extend(data);
        let sum: u32 = message.iter().map(|&v| v as u32).sum();
        message.push((128 - sum % 128) as u8 & 0x7F);
        send(synth, &[0xF0, 0x41, 0x10, 0x42, 0x12]);
        send(synth, &message);
        send(synth, &[0xF7]);
    }

    fn nrpn(synth: &mut Synth, channel: u8, kind: u8, number: u8, v: u8) {
        send(
            synth,
            &[0xB0 | channel, 99, kind, 0xB0 | channel, 98, number, 6, v],
        );
    }

    #[test]
    fn envelopes_get_longer_and_shorter() {
        let start = |v| {
            let mut synth = synth(&[]);
            nrpn(&mut synth, 0, 1, 0x63, v);
            send(&mut synth, &[0x90, 69, 127]);
            peak(&play(&mut synth, 0.05), 0)
        };
        assert!(start(104) < start(64) * 0.5);
        assert_near(start(0), start(64), 0.05);
        let end = |v| {
            // The sound fades in a second
            let mut synth = synth(&[(generator::VOL_ENV + 5, 0)]);
            nrpn(&mut synth, 0, 1, 0x66, v);
            send(&mut synth, &[0x90, 69, 127]);
            play(&mut synth, 0.1);
            send(&mut synth, &[0x80, 69, 0]);
            play(&mut synth, 0.2);
            peak(&play(&mut synth, 0.05), 0)
        };
        assert!(end(0) < end(64) * 0.01);
        assert!(end(96) > end(64) * 3.0);
    }

    #[test]
    fn the_filter_and_vibrato_follow_their_parameters() {
        let level = |key, cutoff, resonance| {
            let mut synth = synth(&[]);
            nrpn(&mut synth, 0, 1, 0x20, cutoff);
            nrpn(&mut synth, 0, 1, 0x21, resonance);
            send(&mut synth, &[0x90, key, 127]);
            play(&mut synth, 0.1);
            peak(&play(&mut synth, 0.1), 0)
        };
        // 3528 Hz, and 1764 Hz near the peak of the filter
        assert!(level(105, 10, 64) < level(105, 64, 64) * 0.5);
        assert!(level(93, 8, 120) > level(93, 8, 64) * 2.0);

        let widest = |depth| {
            // 8 Hz
            let mut synth = synth(&[(generator::VIB_LFO_FREQUENCY, 0)]);
            nrpn(&mut synth, 0, 1, 9, depth);
            send(&mut synth, &[0x90, 69, 127]);
            play(&mut synth, 0.1);
            let parts = (0..12).map(|_| pitch(&play(&mut synth, 0.02)));
            parts.fold(0.0, f32::max)
        };
        assert_near(widest(64), 441.0, 0.004);
        assert_near(widest(0), 441.0, 0.004);
        assert!(widest(127) > 441.0 * 1.015);
    }

    #[test]
    fn keys_of_a_kit_are_changed_until_the_next_kit() {
        let mut synth = synth(&[]);
        let mut hit = |changes: &[(u8, u8)], key| {
            for &(kind, v) in changes {
                nrpn(&mut synth, 9, kind, 69, v);
            }
            send(&mut synth, &[0xB9, 120, 0]);
            play(&mut synth, 0.1);
            send(&mut synth, &[0x99, key, 127]);
            play(&mut synth, 0.05);
            let sound = play(&mut synth, 0.2);
            (pitch(&sound), peak(&sound, 0), peak(&sound, 1))
        };
        let as_it_is = hit(&[], 69);
        let changed = hit(&[(0x18, 76), (0x1A, 90), (0x1C, 1)], 69);
        assert_near(changed.0, as_it_is.0 * 2.0, 0.01);
        assert!(changed.1.hypot(changed.2) < as_it_is.1.hypot(as_it_is.2) * 0.6);
        // Left
        let left = hit(&[(0x1C, 2)], 69);
        assert!(left.1 > left.2 * 10.0, "{left:?}");
        // Other keys are as they were
        assert_near(hit(&[], 57).0, as_it_is.0 / 2.0, 0.01);
        send(&mut synth, &[0xC9, 0, 0xB9, 120, 0]);
        play(&mut synth, 0.1);
        send(&mut synth, &[0x99, 69, 127]);
        play(&mut synth, 0.05);
        assert_near(pitch(&play(&mut synth, 0.2)), as_it_is.0, 0.01);
    }

    #[test]
    fn data_goes_to_addresses_one_after_the_other() {
        let mut synth = synth(&[]);
        // Volume, key shift and pan of all
        set(&mut synth, [0x40, 0, 4], &[127, 0x40 + 12, 0x40]);
        // Part 1 is the second block
        set(&mut synth, [0x40, 0x11, 0x16], &[0x40 - 24]);
        send(&mut synth, &[0x90, 69, 127]);
        play(&mut synth, 0.05);
        assert_near(pitch(&play(&mut synth, 0.2)), 220.5, 0.01);
        // 50 cents for A
        set(&mut synth, [0x40, 0x12, 0x49], &[0x40 + 50]);
        assert_eq!(synth.channels[1].gs.scale[9], 50);
        // +10 cents, four bits at a time
        set(&mut synth, [0x40, 0, 0], &[0, 4, 6, 4, 127, 0x40]);
        assert_near(synth.gs.cents(), 10.0, 0.001);
        set(&mut synth, [0x40, 0x22, 0x10], &[0x40 + 12]);
        assert_eq!(synth.channels[1].bend_range, [12, 0]);
        // GS on puts everything back
        set(&mut synth, [0x40, 0, 0x7F], &[0]);
        assert_eq!(synth.gs.cents(), 0.0);
        assert_eq!(synth.channels[0].gs.key_shift, 0);
        assert_eq!(synth.channels[1].bend_range, [2, 0]);
    }

    #[test]
    fn a_wrong_checksum_or_length_changes_nothing() {
        let mut synth = synth(&[]);
        for message in [
            &[0x40, 0, 5, 0x40 + 12, 0][..],
            &[0x40, 0, 5, 0x3B],
            &[0x40, 0, 5],
            &[0x40],
            &[],
        ] {
            send(&mut synth, &[0xF0, 0x41, 0x10, 0x42, 0x12]);
            send(&mut synth, message);
            send(&mut synth, &[0xF7]);
            assert_eq!(synth.gs.cents(), 0.0);
        }
    }

    #[test]
    fn parts_choose_channels_keys_and_velocities() {
        let mut synth = synth(&[]);
        // Parts 1 and 2 both play channel 1, each with half the keys
        set(&mut synth, [0x40, 0x12, 2], &[0]);
        set(&mut synth, [0x40, 0x11, 0x1D], &[0, 59]);
        set(&mut synth, [0x40, 0x12, 0x1D], &[60, 127]);
        send(&mut synth, &[0x90, 50, 100, 70, 100]);
        let parts: Vec<_> = synth.voices.iter().map(|v| (v.channel, v.key)).collect();
        assert_eq!(parts, [(0, 50), (1, 70)]);
        send(&mut synth, &[0x80, 50, 0, 70, 0]);
        assert!(synth.voices.iter().all(|voice| voice.is_released()));
        // Channel 2 has no part now
        send(&mut synth, &[0x91, 70, 100]);
        assert_eq!(synth.voice_count(), 2);

        let mut part = Part::default();
        assert_eq!(part.velocity(60, 90), Some(90));
        part.velocity_depth = 32;
        part.velocity_offset = 74;
        assert_eq!(part.velocity(60, 90), Some(65));
    }

    #[test]
    fn general_midi_turns_the_parameters_off() {
        let mut synth = synth(&[]);
        send(&mut synth, &[0xF0, 0x7E, 0x7F, 9, 1, 0xF7]);
        nrpn(&mut synth, 0, 1, 0x20, 10);
        assert_eq!(synth.channels[0].gs.tone, [0; 8]);
        set(&mut synth, [0x40, 0, 0x7F], &[0]);
        nrpn(&mut synth, 0, 1, 0x20, 10);
        assert_eq!(synth.channels[0].gs.tone[2], -54);
        // Data entry is for the registered one again
        send(&mut synth, &[0xB0, 101, 0, 100, 0, 6, 5]);
        assert_eq!(synth.channels[0].gs.tone[2], -54);
        assert_eq!(synth.channels[0].bend_range[0], 5);
    }

    #[test]
    fn an_echo_comes_back_after_its_time_from_side_to_side() {
        let mut synth = synth(&[]);
        set(&mut synth, [0x40, 1, 0x30], &[7]);
        // 400 ms
        set(&mut synth, [0x40, 1, 0x34], &[100]);
        send(&mut synth, &[0xB0, 91, 127, 0x90, 69, 127]);
        play(&mut synth, 0.05);
        send(&mut synth, &[0xB0, 120, 0]);
        play(&mut synth, 0.25);
        let quiet = play(&mut synth, 0.05);
        assert!(peak(&quiet, 0).max(peak(&quiet, 1)) < 1e-4);
        play(&mut synth, 0.04);
        let left = play(&mut synth, 0.1);
        assert!(peak(&left, 0) > 0.01 && peak(&left, 1) < 1e-4);
        play(&mut synth, 0.3);
        let right = play(&mut synth, 0.1);
        assert!(peak(&right, 1) > 0.01 && peak(&right, 0) < 1e-4);
    }

    #[test]
    fn the_level_and_time_of_the_reverb() {
        let after = |settings: &[(u8, u8)]| {
            let mut synth = synth(&[]);
            for &(at, v) in settings {
                set(&mut synth, [0x40, 1, at], &[v]);
            }
            send(&mut synth, &[0xB0, 91, 127, 0x90, 69, 127]);
            play(&mut synth, 0.3);
            send(&mut synth, &[0xB0, 120, 0]);
            play(&mut synth, 0.3);
            peak(&play(&mut synth, 0.1), 0)
        };
        let normal = after(&[]);
        assert_eq!(after(&[(0x30, 4)]), normal);
        assert_eq!(after(&[(0x33, 0)]), 0.0);
        assert!(after(&[(0x30, 0)]) < normal * 0.5);
        assert!(after(&[(0x34, 127)]) > normal * 1.5);
    }

    /// Nothing that music can set makes the sound grow without end
    #[test]
    fn effects_stay_bounded() {
        for kind in 0..8 {
            let mut synth = synth(&[]);
            set(&mut synth, [0x40, 1, 0x30], &[kind]);
            set(&mut synth, [0x40, 1, 0x34], &[127, 127]);
            set(&mut synth, [0x40, 1, 0x38], &[kind]);
            set(&mut synth, [0x40, 1, 0x3A], &[127; 6]);
            send(&mut synth, &[0xB0, 91, 127, 93, 127, 0x90, 69, 127]);
            play(&mut synth, 2.0);
            send(&mut synth, &[0x80, 69, 0]);
            let first = play(&mut synth, 2.0);
            let later = play(&mut synth, 2.0);
            let loudest = |sound: &[[f32; 2]]| peak(sound, 0).max(peak(sound, 1));
            assert!(loudest(&first) < 20.0, "{kind}: {}", loudest(&first));
            assert!(loudest(&later) < loudest(&first), "{kind}");
        }
    }

    /// Save states from before GS have none of it
    #[test]
    fn an_older_save_state_loads() {
        let mut synth = synth(&[]);
        send(&mut synth, &[0x90, 69, 127]);
        play(&mut synth, 0.05);
        let mut state = serde_json::to_value(&synth).unwrap();
        fn remove(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Object(map) => {
                    for name in [
                        "gs", "random", "pan", "sends", "q", "settings", "darker", "echo",
                        "echo_at",
                    ] {
                        // The pan of a channel is a number of General MIDI
                        if name != "pan" || map.contains_key("region") {
                            map.remove(name);
                        }
                    }
                    map.values_mut().for_each(remove);
                }
                serde_json::Value::Array(all) => all.iter_mut().for_each(remove),
                _ => {}
            }
        }
        remove(&mut state);
        let mut old: Synth = serde_json::from_value(state).unwrap();
        old.restore(synth.font().clone());
        assert_eq!(play(&mut old, 0.1), play(&mut synth, 0.1));
    }
}

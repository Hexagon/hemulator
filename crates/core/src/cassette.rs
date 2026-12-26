//! Cassette tape as a one-bit signal
//!
//! Home computers read and write tapes through a comparator, so a tape is
//! modelled as a list of pulses: the time in microseconds between two level
//! changes. The list can be loaded from and saved to WAV recordings, Commodore's
//! TAP files and the CAS files of the MSX ([`cas`]), and loaded from bit streams in
//! the Kansas City style (`.bit`: one character per bit cell).
//!
//! [`Cassette`] has no notion of what the computer stores on it, so any system
//! with a cassette port can use it. [`TapeDeck`] is a recorder with such a tape.

pub mod cas;
mod deck;

pub use deck::TapeDeck;

/// Sample rate of saved recordings
const WAV_RATE: u32 = 44_100;
/// Pulses longer than this are pauses, not data
const PAUSE_US: u32 = 5_000;
/// Longest pause in a saved recording
const MAX_PULSE_US: u32 = 2_000_000;

/// Signatures of TAP files for the C64 (also VIC-20) and the C16
const TAP_SIGNATURES: [&[u8]; 2] = [b"C64-TAPE-RAW", b"C16-TAPE-RAW"];
const TAP_HEADER: usize = 20;
/// Clocks that TAP files count in: PAL and NTSC of the C64, VIC-20 and C16
const TAP_CLOCKS: [[u64; 2]; 3] = [
    [985_248, 1_022_727],
    [1_108_405, 1_022_727],
    [886_724, 894_886],
];

/// Error when loading a tape image
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CassetteError {
    /// None of the supported files
    UnknownFormat,
    /// Not 8 or 16-bit PCM, or a damaged header
    UnsupportedWav,
    /// Unknown version of a TAP file, or a damaged header
    UnsupportedTap,
}

impl std::fmt::Display for CassetteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownFormat => "not a WAV recording, TAP file, CAS file or .bit stream",
            Self::UnsupportedWav => "unsupported WAV encoding (only 8 and 16-bit PCM)",
            Self::UnsupportedTap => "unsupported or damaged TAP file",
        })
    }
}

impl std::error::Error for CassetteError {}

/// Kind of file that a tape comes from
#[derive(Debug, Clone, Default, PartialEq)]
enum Format {
    #[default]
    Wav,
    Tap,
    /// The bytes of the file, which the signal does not show exactly
    Cas(Vec<u8>),
    /// Cannot be written
    Bits,
}

/// A tape in a recorder, with the position of the head
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cassette {
    /// Time between level changes in µs. The level is low during the first one.
    pulses: Vec<u32>,
    /// Pulse under the head
    index: usize,
    /// Time into that pulse in µs
    offset: f64,
    /// Total playing time in µs
    length_us: u64,
    format: Format,
}

impl Cassette {
    /// Load a tape image. An empty file is a blank tape.
    pub fn load(data: &[u8]) -> Result<Self, CassetteError> {
        let (pulses, format) = if data.is_empty() {
            (Vec::new(), Format::Wav)
        } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WAVE" {
            (wav_pulses(data)?, Format::Wav)
        } else if TAP_SIGNATURES.iter().any(|s| data.starts_with(s)) {
            (tap_pulses(data)?, Format::Tap)
        } else if data.starts_with(&cas::SIGNATURE) {
            (cas::pulses(data), Format::Cas(data.to_vec()))
        } else if data
            .iter()
            .all(|c| matches!(c, b'0' | b'1' | b' ' | b'\r' | b'\n'))
        {
            (bit_pulses(data), Format::Bits)
        } else {
            return Err(CassetteError::UnknownFormat);
        };
        Ok(Self {
            length_us: total(&pulses),
            pulses,
            format,
            ..Self::default()
        })
    }

    /// True if nothing is recorded on the tape: the signal never changes
    pub fn is_blank(&self) -> bool {
        self.pulses.len() < 2
    }

    /// False if the file is of a kind that recordings cannot be saved in
    pub fn is_writable(&self) -> bool {
        self.format != Format::Bits
    }

    /// Kind of the first file on a tape from a CAS file
    pub fn first_file(&self) -> Option<cas::FileType> {
        match &self.format {
            Format::Cas(data) => cas::first_file(data),
            _ => None,
        }
    }

    /// Current level of the playback signal
    pub fn level(&self) -> bool {
        self.index % 2 == 1
    }

    /// Move the tape forward. At the end it starts over, so that a program can be
    /// found wherever the tape happens to be.
    pub fn advance(&mut self, micros: f64) {
        if self.length_us == 0 {
            return;
        }
        self.offset += micros;
        while self.offset >= self.pulses[self.index] as f64 {
            self.offset -= self.pulses[self.index] as f64;
            self.index = (self.index + 1) % self.pulses.len();
        }
    }

    /// Move the head to the start of the tape
    pub fn rewind(&mut self) {
        self.index = 0;
        self.offset = 0.0;
    }

    /// Position of the head, for save states
    pub fn position(&self) -> (usize, f64) {
        (self.index, self.offset)
    }

    /// Restore a position; one beyond the end of the tape rewinds it
    pub fn set_position(&mut self, (index, offset): (usize, f64)) {
        if index < self.pulses.len() && offset.is_finite() {
            self.index = index;
            self.offset = offset.max(0.0);
        } else {
            self.rewind();
        }
    }

    /// Add a recording to the end of the tape: the times between its level
    /// changes in µs, starting with the low level
    pub fn append(&mut self, recording: &[u32]) {
        if self.is_blank() {
            self.pulses = vec![MAX_PULSE_US / 2, 0];
        } else if self.pulses.len() % 2 == 1 {
            self.pulses.push(0);
        }
        self.pulses
            .extend(recording.iter().map(|&p| p.min(MAX_PULSE_US)));
        self.length_us = total(&self.pulses);
        if let Format::Cas(data) = &mut self.format {
            if data.ends_with(&cas::SIGNATURE) {
                // A block without contents: the file was made as a blank tape
                data.truncate(data.len() - cas::SIGNATURE.len());
            }
            data.resize(data.len().next_multiple_of(cas::SIGNATURE.len()), 0);
            data.extend(cas::from_pulses(recording));
        }
    }

    /// The tape as a file of the kind that it comes from. A new tape gives a WAV
    /// recording.
    pub fn to_file(&self) -> Vec<u8> {
        match &self.format {
            Format::Tap => self.to_tap(),
            Format::Cas(data) => data.clone(),
            Format::Wav | Format::Bits => self.to_wav(),
        }
    }

    /// The tape as a TAP file for a PAL C64. It has the falling edges only.
    pub fn to_tap(&self) -> Vec<u8> {
        let mut data = TAP_SIGNATURES[0].to_vec();
        data.extend([1, 0, 0, 0]);
        data.extend([0; 4]);
        let (mut time_us, mut last) = (0u64, 0u64);
        for wave in self.pulses.chunks(2) {
            time_us += total(wave);
            let now = time_us * TAP_CLOCKS[0][0] / 1_000_000;
            let cycles = now - last;
            last = now;
            match (cycles + 4) / 8 {
                units @ 1..=255 => data.push(units as u8),
                _ => {
                    data.push(0);
                    data.extend(&(cycles.min(0xFF_FFFF) as u32).to_le_bytes()[..3]);
                }
            }
        }
        let size = (data.len() - TAP_HEADER) as u32;
        data[16..20].copy_from_slice(&size.to_le_bytes());
        data
    }

    /// The tape as a WAV recording (8-bit mono)
    pub fn to_wav(&self) -> Vec<u8> {
        let mut samples = Vec::new();
        let mut time_us = 0u64;
        for (i, &pulse) in self.pulses.iter().enumerate() {
            time_us += pulse as u64;
            let end = (time_us * WAV_RATE as u64 / 1_000_000) as usize;
            // A tape does not hold a constant level: pauses are in the middle
            let level = match (pulse > PAUSE_US, i % 2 == 1) {
                (true, _) => 0x80,
                (false, true) => 0xE0,
                (false, false) => 0x20,
            };
            samples.resize(end, level);
        }
        let mut wav = Vec::with_capacity(44 + samples.len());
        wav.extend(b"RIFF");
        wav.extend((36 + samples.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes()); // PCM
        wav.extend(1u16.to_le_bytes()); // mono
        wav.extend(WAV_RATE.to_le_bytes());
        wav.extend(WAV_RATE.to_le_bytes()); // bytes per second
        wav.extend(1u16.to_le_bytes()); // block size
        wav.extend(8u16.to_le_bytes()); // bits per sample
        wav.extend(b"data");
        wav.extend((samples.len() as u32).to_le_bytes());
        wav.extend(samples);
        wav
    }
}

fn total(pulses: &[u32]) -> u64 {
    pulses.iter().map(|&p| p as u64).sum()
}

/// Pulses of a TAP file, each of which is a full wave from one falling edge to
/// the next (half a wave in version 2)
fn tap_pulses(data: &[u8]) -> Result<Vec<u32>, CassetteError> {
    if data.len() < TAP_HEADER || data[12] > 2 {
        return Err(CassetteError::UnsupportedTap);
    }
    let (version, platform, video) = (data[12], data[13], data[14]);
    let clocks = TAP_CLOCKS[(platform as usize).min(2)];
    let clock = clocks[video as usize & 1];
    let mut pulses = Vec::new();
    let (mut cycles, mut last_us) = (0u64, 0u64);
    let mut until = |cycles: u64| {
        let now_us = cycles * 1_000_000 / clock;
        let pulse = (now_us - last_us) as u32;
        last_us = now_us;
        pulse
    };
    let mut bytes = data[TAP_HEADER..].iter().map(|&b| b as u64);
    while let Some(byte) = bytes.next() {
        let length = match byte {
            0 if version == 0 => 256 * 8,
            0 => {
                let mut next = || bytes.next().unwrap_or(0);
                next() | next() << 8 | next() << 16
            }
            _ => byte * 8,
        };
        if version < 2 {
            pulses.push(until(cycles + length / 2));
        }
        cycles += length;
        pulses.push(until(cycles));
    }
    Ok(pulses)
}

/// Bit stream: '1' is two cycles of 2400 Hz, '0' one cycle of 1200 Hz and a
/// space is one bit cell of silence
fn bit_pulses(data: &[u8]) -> Vec<u32> {
    let mut pulses = vec![0];
    for c in data {
        match c {
            b'1' => pulses.extend([208, 209, 208, 208]),
            b'0' => pulses.extend([417, 416]),
            b' ' => {
                // Stay low for the whole cell
                if pulses.len() % 2 == 0 {
                    pulses.push(0);
                }
                if let Some(last) = pulses.last_mut() {
                    *last += 833;
                }
            }
            _ => {}
        }
    }
    pulses
}

/// Level changes in a WAV recording (first channel)
fn wav_pulses(data: &[u8]) -> Result<Vec<u32>, CassetteError> {
    let u16_at = |p: usize| u16::from_le_bytes([data[p], data[p + 1]]);
    let u32_at = |p: usize| u32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);

    let mut format = None;
    let mut pos = 12;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let start = pos + 8;
        let size = u32_at(pos + 4) as usize;
        let end = start.saturating_add(size).min(data.len());
        if id == b"fmt " && end - start >= 16 {
            format = Some((
                u16_at(start),
                u16_at(start + 2),
                u32_at(start + 4),
                u16_at(start + 14),
            ));
        } else if id == b"data" {
            let Some((1 | 0xFFFE, channels @ 1.., rate @ 1.., bits @ (8 | 16))) = format else {
                return Err(CassetteError::UnsupportedWav);
            };
            let frame = channels as usize * bits as usize / 8;
            let samples: Vec<f32> = data[start..end]
                .chunks_exact(frame)
                .map(|s| match bits {
                    8 => s[0] as f32 / 128.0 - 1.0,
                    _ => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                })
                .collect();
            return Ok(level_changes(&samples, rate));
        }
        pos = end + (size & 1);
    }
    Err(CassetteError::UnsupportedWav)
}

/// Turn an analog signal into pulses with a comparator. The threshold follows
/// the DC level, with hysteresis relative to the loudness, so quiet, offset and
/// noisy recordings work.
fn level_changes(samples: &[f32], rate: u32) -> Vec<u32> {
    let step = 1.0 / rate as f32;
    let dc_rate = (step / 0.005).min(1.0);
    let decay = 1.0 - (step / 0.02).min(1.0);
    let mut dc = samples.first().copied().unwrap_or(0.0);
    let mut peak = 0.0f32;
    let mut level = false;
    let mut changed_us = 0u64;
    let mut pulses = Vec::new();
    for (i, &sample) in samples.iter().enumerate() {
        dc += (sample - dc) * dc_rate;
        let signal = sample - dc;
        peak = (peak * decay).max(signal.abs());
        let threshold = (peak * 0.2).max(0.01);
        let new_level = if level {
            signal > -threshold
        } else {
            signal > threshold
        };
        if new_level != level {
            level = new_level;
            let now_us = i as u64 * 1_000_000 / rate as u64;
            pulses.push((now_us - changed_us) as u32);
            changed_us = now_us;
        }
    }
    let end_us = samples.len() as u64 * 1_000_000 / rate as u64;
    pulses.push((end_us - changed_us) as u32);
    pulses
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lengths of the pulses seen when playing the whole tape in 10 µs steps
    fn play(tape: &mut Cassette, total_us: u32) -> Vec<u32> {
        let mut pulses = Vec::new();
        let (mut level, mut length) = (tape.level(), 0);
        for _ in 0..total_us / 10 {
            tape.advance(10.0);
            length += 10;
            if tape.level() != level {
                level = tape.level();
                pulses.push(length);
                length = 0;
            }
        }
        pulses
    }

    #[test]
    fn new_tape_is_blank_also_when_loaded_again() {
        let new = Cassette::default().to_wav();
        let mut tape = Cassette::load(&new).unwrap();
        assert!(tape.is_blank());
        tape.append(&[1000, 500, 500]);
        assert!(!Cassette::load(&tape.to_file()).unwrap().is_blank());
    }

    #[test]
    fn bit_stream_uses_1200_and_2400_hz() {
        let mut tape = Cassette::load(b"  01").unwrap();
        let pulses = play(&mut tape, 3300);
        assert_eq!(pulses.len(), 6);
        for (pulse, expected) in pulses.iter().zip([1666, 417, 416, 208, 209, 208]) {
            assert!(pulse.abs_diff(expected) <= 10, "{pulses:?}");
        }
    }

    #[test]
    fn recording_survives_wav_round_trip() {
        let mut tape = Cassette::load(b"").unwrap();
        assert!(tape.is_blank());
        let recording: Vec<u32> = (0..400).map(|i| [417, 208, 625][i % 3]).collect();
        tape.append(&recording);
        let copy = Cassette::load(&tape.to_wav()).unwrap();
        // The first pulse has the level of the pause before it
        let loaded = &copy.pulses[copy.pulses.len() - 399..];
        for (a, b) in loaded.iter().zip(&recording[1..]) {
            assert!(a.abs_diff(*b) <= 24, "{a} != {b}");
        }
    }

    #[test]
    fn tap_files() {
        let mut data = b"C64-TAPE-RAW\x01\0\0\0".to_vec();
        data.extend(6u32.to_le_bytes());
        // Two short pulses, and one of 10000 cycles
        data.extend([0x30, 0x42, 0, 0x10, 0x27, 0]);
        let tape = Cassette::load(&data).unwrap();
        assert_eq!(tape.pulses, [194, 195, 268, 268, 5075, 5075]);
        assert_eq!(tape.to_tap(), data);
        for length in 12..data.len() {
            assert_eq!(Cassette::load(&data[..length]).is_ok(), length >= 20);
        }
        data[12] = 9;
        assert_eq!(Cassette::load(&data), Err(CassetteError::UnsupportedTap));
    }

    #[test]
    fn tape_starts_over_at_the_end() {
        let mut tape = Cassette::load(b"0").unwrap();
        tape.advance(1000.0);
        let position = tape.clone();
        tape.advance(833.0);
        assert_eq!(tape, position);
        tape.rewind();
        assert!(!tape.level());
    }

    #[test]
    fn damaged_files_are_rejected() {
        assert_eq!(Cassette::load(b"hello"), Err(CassetteError::UnknownFormat));
        let wav = Cassette::load(b"0101").unwrap().to_wav();
        for length in 12..44 {
            assert!(Cassette::load(&wav[..length]).is_err());
        }
        let mut stereo24 = wav.clone();
        stereo24[34] = 24;
        assert_eq!(
            Cassette::load(&stereo24),
            Err(CassetteError::UnsupportedWav)
        );
    }
}

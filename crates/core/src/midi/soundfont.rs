//! SoundFont 2 banks: instruments made of samples
//!
//! A preset has zones, each for some keys and velocities, that name an
//! instrument. The instrument has zones that name a sample. Both kinds of zone
//! have generators, the settings of a voice; those of the preset are added.
//!
//! Samples are 16 bits, or compressed in a form that is only used by the bank
//! that is built into Hemulator (`packaging/soundfont/make.py` writes it). Bit 4
//! of the sample type is set for those, as in the SF3 format of MuseScore, but
//! all samples share the tables of the codec, which take 4 KB:
//!
//! - Chunk `vhdr` in the list `sdta`: length of the Vorbis identification header
//!   (32 bits), that header, and the setup header
//! - The start and end of a sample are bytes in `smpl`. There is the number of
//!   samples (32 bits), then packets, each after its length (16 bits)
//! - The loop counts samples from the start of the sample
//!
//! A sample is decompressed when it is first played. The codec comes from the
//! caller, see [`Decode`].
//!
//! Modulators in the file are ignored; the synthesizer has the standard ones.
//!
//! Reference: SoundFont Technical Specification, version 2.04.

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

/// Decompress Vorbis packets with one channel, given the identification and the
/// setup header
pub type Decode = fn(identification: &[u8], setup: &[u8], packets: &[&[u8]]) -> Vec<i16>;

/// Numbers of the generators
pub mod generator {
    pub const START: usize = 0;
    pub const END: usize = 1;
    pub const LOOP_START: usize = 2;
    pub const LOOP_END: usize = 3;
    pub const START_COARSE: usize = 4;
    pub const MOD_LFO_TO_PITCH: usize = 5;
    pub const VIB_LFO_TO_PITCH: usize = 6;
    pub const MOD_ENV_TO_PITCH: usize = 7;
    pub const FILTER_CUTOFF: usize = 8;
    pub const FILTER_Q: usize = 9;
    pub const MOD_LFO_TO_FILTER: usize = 10;
    pub const MOD_ENV_TO_FILTER: usize = 11;
    pub const END_COARSE: usize = 12;
    pub const MOD_LFO_TO_VOLUME: usize = 13;
    pub const CHORUS: usize = 15;
    pub const REVERB: usize = 16;
    pub const PAN: usize = 17;
    pub const MOD_LFO_DELAY: usize = 21;
    pub const MOD_LFO_FREQUENCY: usize = 22;
    pub const VIB_LFO_DELAY: usize = 23;
    pub const VIB_LFO_FREQUENCY: usize = 24;
    /// Delay, attack, hold, decay, sustain, release, and what a key changes
    /// hold and decay
    pub const MOD_ENV: usize = 25;
    pub const VOL_ENV: usize = 33;
    pub const INSTRUMENT: usize = 41;
    pub const KEYS: usize = 43;
    pub const VELOCITIES: usize = 44;
    pub const LOOP_START_COARSE: usize = 45;
    pub const KEY: usize = 46;
    pub const VELOCITY: usize = 47;
    pub const ATTENUATION: usize = 48;
    pub const LOOP_END_COARSE: usize = 50;
    pub const COARSE_TUNE: usize = 51;
    pub const FINE_TUNE: usize = 52;
    pub const SAMPLE: usize = 53;
    pub const SAMPLE_MODES: usize = 54;
    pub const SCALE_TUNING: usize = 56;
    pub const EXCLUSIVE_CLASS: usize = 57;
    pub const ROOT_KEY: usize = 58;
    pub const COUNT: usize = 59;

    /// Those that a preset cannot change
    pub const ONLY_INSTRUMENT: [usize; 12] = [
        START,
        END,
        LOOP_START,
        LOOP_END,
        START_COARSE,
        END_COARSE,
        LOOP_START_COARSE,
        KEY,
        VELOCITY,
        LOOP_END_COARSE,
        SAMPLE_MODES,
        EXCLUSIVE_CLASS,
    ];
}

/// Settings of a zone
#[derive(Clone, Copy)]
pub struct Generators {
    /// A bit for each that is there
    set: u64,
    values: [i16; generator::COUNT],
}

impl Generators {
    const EMPTY: Self = Self {
        set: 0,
        values: [0; generator::COUNT],
    };

    fn standard() -> [i32; generator::COUNT] {
        use generator::*;
        let mut values = [0; COUNT];
        for number in [
            MOD_LFO_DELAY,
            VIB_LFO_DELAY,
            // Delay, attack, hold, decay and release
            MOD_ENV,
            MOD_ENV + 1,
            MOD_ENV + 2,
            MOD_ENV + 3,
            MOD_ENV + 5,
            VOL_ENV,
            VOL_ENV + 1,
            VOL_ENV + 2,
            VOL_ENV + 3,
            VOL_ENV + 5,
        ] {
            values[number] = -12_000;
        }
        values[FILTER_CUTOFF] = 13_500;
        values[SCALE_TUNING] = 100;
        for number in [KEY, VELOCITY, ROOT_KEY] {
            values[number] = -1;
        }
        values
    }

    fn write(&mut self, number: usize, v: i16) {
        if number < generator::COUNT {
            self.set |= 1 << number;
            self.values[number] = v;
        }
    }

    fn get(&self, number: usize) -> Option<i16> {
        (self.set >> number & 1 != 0).then_some(self.values[number])
    }

    fn each(&self) -> impl Iterator<Item = (usize, i16)> + '_ {
        (0..generator::COUNT).filter_map(|number| Some((number, self.get(number)?)))
    }

    fn contains(&self, number: usize, v: u8) -> bool {
        let Some(range) = self.get(number) else {
            return true;
        };
        let [low, high] = range.to_le_bytes();
        (low..=high).contains(&v)
    }
}

struct Preset {
    bank: u16,
    program: u16,
    zones: Vec<Generators>,
}

struct Sample {
    start: usize,
    end: usize,
    loop_start: usize,
    loop_end: usize,
    rate: u32,
    root_key: u8,
    correction: i8,
    compressed: bool,
    pcm: OnceLock<Arc<[i16]>>,
}

/// What a voice needs to play a note
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Region {
    #[serde(with = "crate::serde_state::big_array")]
    pub generators: [i32; generator::COUNT],
    /// Not saved: found again in the bank through `source`
    #[serde(skip, default = "no_samples")]
    pub pcm: Arc<[i16]>,
    /// Bank, program, key and velocity that [`SoundFont::regions`] was asked
    /// for, and the place in its answer
    pub source: (u16, u16, u8, u8, usize),
    /// Samples from the start, before the generators move it
    pub loop_start: usize,
    pub loop_end: usize,
    pub rate: u32,
    pub root_key: u8,
    /// In cents
    pub correction: i8,
}

/// Why a file cannot be used
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotASoundFont,
    Truncated,
    MissingChunk(&'static str),
    BadIndex,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::NotASoundFont => write!(f, "not a SoundFont"),
            Self::Truncated => write!(f, "the SoundFont is cut off"),
            Self::MissingChunk(name) => write!(f, "the SoundFont lacks its {name} chunk"),
            Self::BadIndex => write!(f, "the SoundFont has records that point outside it"),
        }
    }
}

impl std::error::Error for Error {}

/// A bank of instruments
pub struct SoundFont {
    file: Cow<'static, [u8]>,
    /// Where the samples are in the file
    samples_at: usize,
    identification: std::ops::Range<usize>,
    setup: std::ops::Range<usize>,
    decode: Option<Decode>,
    presets: Vec<Preset>,
    instruments: Vec<Vec<Generators>>,
    samples: Vec<Sample>,
}

fn no_samples() -> Arc<[i16]> {
    Arc::new([])
}

impl Default for SoundFont {
    /// A bank without instruments
    fn default() -> Self {
        Self {
            file: Cow::Borrowed(&[]),
            samples_at: 0,
            identification: 0..0,
            setup: 0..0,
            decode: None,
            presets: Vec::new(),
            instruments: Vec::new(),
            samples: Vec::new(),
        }
    }
}

impl std::fmt::Debug for SoundFont {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("SoundFont")
            .field("presets", &self.presets.len())
            .field("samples", &self.samples.len())
            .finish()
    }
}

/// Name and position
type Chunk = ([u8; 4], std::ops::Range<usize>);

/// The chunks of a RIFF file from `at` to `end`
fn chunks(file: &[u8], mut at: usize, end: usize) -> Result<Vec<Chunk>, Error> {
    let mut found = Vec::new();
    while at + 8 <= end {
        let name = file[at..at + 4].try_into().unwrap();
        let start = at + 8;
        let length = u32_at(file, at + 4);
        if length > end - start {
            return Err(Error::Truncated);
        }
        found.push((name, start..start + length));
        at = start + length + (length & 1);
    }
    Ok(found)
}

fn u16_at(v: &[u8], at: usize) -> usize {
    u16::from_le_bytes([v[at], v[at + 1]]) as usize
}

fn u32_at(v: &[u8], at: usize) -> usize {
    u32::from_le_bytes([v[at], v[at + 1], v[at + 2], v[at + 3]]) as usize
}

/// The zones of a preset or an instrument from their bags. Settings of the
/// first zone go for all if it has no `target`.
fn zones(
    bags: &[u8],
    generators: &[u8],
    range: std::ops::Range<usize>,
    target: usize,
) -> Result<Vec<Generators>, Error> {
    let mut common = Generators::EMPTY;
    let mut found = Vec::new();
    for bag in range.clone() {
        if (bag + 2) * 4 > bags.len() {
            return Err(Error::BadIndex);
        }
        let (from, to) = (u16_at(bags, bag * 4), u16_at(bags, bag * 4 + 4));
        let records = generators.get(from * 4..to * 4).ok_or(Error::BadIndex)?;
        let mut zone = common;
        for record in records.as_chunks::<4>().0 {
            zone.write(u16_at(record, 0), u16_at(record, 2) as u16 as i16);
        }
        if zone.get(target).is_some() {
            found.push(zone);
        } else if bag == range.start {
            common = zone;
        }
    }
    Ok(found)
}

impl SoundFont {
    /// Read a bank. `decode` is needed for the one with compressed samples.
    pub fn new(file: impl Into<Cow<'static, [u8]>>, decode: Option<Decode>) -> Result<Self, Error> {
        let file = file.into();
        if file.len() < 12 || &file[..4] != b"RIFF" || &file[8..12] != b"sfbk" {
            return Err(Error::NotASoundFont);
        }
        let mut parts = Vec::new();
        for (name, range) in chunks(&file, 12, file.len())? {
            if &name == b"LIST" && range.len() >= 4 {
                parts.extend(chunks(&file, range.start + 4, range.end)?);
            }
        }
        let part = |name: &'static str| {
            parts
                .iter()
                .find(|(n, _)| n == name.as_bytes())
                .map(|(_, range)| range.clone())
                .ok_or(Error::MissingChunk(name))
        };
        let samples_at = part("smpl")?;
        let (mut identification, mut setup) = (0..0, 0..0);
        if let Ok(tables) = part("vhdr") {
            let length = file[tables.clone()].get(..4).map_or(0, |v| u32_at(v, 0));
            if length + 4 > tables.len() {
                return Err(Error::Truncated);
            }
            identification = tables.start + 4..tables.start + 4 + length;
            setup = identification.end..tables.end;
        }

        let bags = |heads: &[u8], size: usize, field: usize| -> Vec<(usize, usize)> {
            let count = (heads.len() / size).saturating_sub(1);
            (0..count)
                .map(|i| {
                    let at = i * size + field;
                    (u16_at(heads, at), u16_at(heads, at + size))
                })
                .collect()
        };
        let heads = &file[part("phdr")?];
        let (zone_bags, records) = (&file[part("pbag")?], &file[part("pgen")?]);
        let presets = bags(heads, 38, 24)
            .into_iter()
            .zip(heads.as_chunks::<38>().0)
            .map(|((from, to), head)| {
                Ok(Preset {
                    program: u16_at(head, 20) as u16,
                    bank: u16_at(head, 22) as u16,
                    zones: zones(zone_bags, records, from..to, generator::INSTRUMENT)?,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let heads = &file[part("inst")?];
        let (zone_bags, records) = (&file[part("ibag")?], &file[part("igen")?]);
        let instruments = bags(heads, 22, 20)
            .into_iter()
            .map(|(from, to)| zones(zone_bags, records, from..to, generator::SAMPLE))
            .collect::<Result<Vec<_>, _>>()?;

        let heads = file[part("shdr")?].as_chunks::<46>().0;
        let samples = heads[..heads.len().saturating_sub(1)]
            .iter()
            .map(|head| {
                let compressed = u16_at(head, 44) & 0x10 != 0;
                let (mut start, mut end) = (u32_at(head, 20), u32_at(head, 24));
                let (mut loop_start, mut loop_end) = (u32_at(head, 28), u32_at(head, 32));
                if !compressed {
                    loop_start = loop_start.saturating_sub(start);
                    loop_end = loop_end.saturating_sub(start);
                    start *= 2;
                    end *= 2;
                }
                if start > end || end > samples_at.len() || compressed && end - start < 4 {
                    return Err(Error::BadIndex);
                }
                Ok(Sample {
                    start,
                    end,
                    loop_start,
                    loop_end,
                    rate: u32_at(head, 36) as u32,
                    root_key: head[40],
                    correction: head[41] as i8,
                    compressed,
                    pcm: OnceLock::new(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        let inside = |zones: &[Generators], target, count| {
            zones.iter().all(|zone| {
                zone.get(target)
                    .is_some_and(|v| (v as u16 as usize) < count)
            })
        };
        if !presets
            .iter()
            .all(|p| inside(&p.zones, generator::INSTRUMENT, instruments.len()))
            || !instruments
                .iter()
                .all(|zones| inside(zones, generator::SAMPLE, samples.len()))
        {
            return Err(Error::BadIndex);
        }
        Ok(Self {
            samples_at: samples_at.start,
            file,
            identification,
            setup,
            decode,
            presets,
            instruments,
            samples,
        })
    }

    /// Whether there is an instrument for the program
    pub fn has_preset(&self, bank: u16, program: u16) -> bool {
        self.preset(bank, program).is_some()
    }

    fn preset(&self, bank: u16, program: u16) -> Option<&Preset> {
        self.presets
            .iter()
            .find(|p| p.bank == bank && p.program == program)
    }

    /// What sounds for a note
    pub fn regions(&self, bank: u16, program: u16, key: u8, velocity: u8) -> Vec<Region> {
        let hears = |zone: &&Generators| {
            zone.contains(generator::KEYS, key) && zone.contains(generator::VELOCITIES, velocity)
        };
        let mut regions = Vec::new();
        let Some(preset) = self.preset(bank, program) else {
            return regions;
        };
        for outer in preset.zones.iter().filter(hears) {
            let instrument = outer.values[generator::INSTRUMENT] as u16 as usize;
            for inner in self.instruments[instrument].iter().filter(hears) {
                let mut generators = Generators::standard();
                for (number, v) in inner.each() {
                    generators[number] = v as i32;
                }
                for (number, v) in outer.each() {
                    if !generator::ONLY_INSTRUMENT.contains(&number) {
                        generators[number] += v as i32;
                    }
                }
                let sample = &self.samples[inner.values[generator::SAMPLE] as u16 as usize];
                regions.push(Region {
                    source: (bank, program, key, velocity, regions.len()),
                    generators,
                    pcm: self.pcm(sample),
                    loop_start: sample.loop_start,
                    loop_end: sample.loop_end,
                    rate: sample.rate,
                    root_key: sample.root_key,
                    correction: sample.correction,
                });
            }
        }
        regions
    }

    fn pcm(&self, sample: &Sample) -> Arc<[i16]> {
        let read = || {
            let data = &self.file[self.samples_at + sample.start..self.samples_at + sample.end];
            if !sample.compressed {
                let words = data.as_chunks::<2>().0;
                return words.iter().map(|&v| i16::from_le_bytes(v)).collect();
            }
            let count = u32_at(data, 0);
            let mut packets = Vec::new();
            let mut rest = &data[4..];
            while let Some((length, after)) = rest.split_first_chunk::<2>() {
                let length = u16::from_le_bytes(*length) as usize;
                let Some((packet, after)) = after.split_at_checked(length) else {
                    break;
                };
                packets.push(packet);
                rest = after;
            }
            let (identification, setup) = (
                &self.file[self.identification.clone()],
                &self.file[self.setup.clone()],
            );
            let mut pcm = self
                .decode
                .map(|decode| decode(identification, setup, &packets))
                .unwrap_or_default();
            // The last packet has more than what was compressed
            pcm.truncate(count);
            pcm.into()
        };
        sample.pcm.get_or_init(read).clone()
    }
}

/// Banks made by tests
#[cfg(test)]
pub(crate) mod build {
    use super::generator::*;

    fn chunk(name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut v = name.to_vec();
        v.extend((data.len() as u32).to_le_bytes());
        v.extend(data);
        v.resize(v.len().next_multiple_of(2), 0);
        v
    }

    fn bags(zones: &[&[(usize, i16)]]) -> (Vec<u8>, Vec<u8>) {
        let (mut bags, mut generators) = (Vec::new(), Vec::new());
        for zone in zones {
            bags.extend(((generators.len() / 4) as u32).to_le_bytes());
            for (number, v) in *zone {
                generators.extend((*number as u16).to_le_bytes());
                generators.extend(v.to_le_bytes());
            }
        }
        bags.extend(((generators.len() / 4) as u32).to_le_bytes());
        generators.extend([0; 4]);
        (bags, generators)
    }

    pub struct Wave<'a> {
        pub pcm: &'a [i16],
        pub loops: (u32, u32),
        pub key: u8,
    }

    /// Presets (bank and program) that all have the same instrument
    pub fn bank(
        presets: &[(u16, u16)],
        preset_zone: &[(usize, i16)],
        instrument: &[&[(usize, i16)]],
        waves: &[Wave],
    ) -> Vec<u8> {
        let mut heads = Vec::new();
        let last = [(0, 0)];
        for (i, (bank, program)) in presets.iter().chain(&last).enumerate() {
            heads.extend([b'p'; 20]);
            for v in [*program, *bank, i as u16] {
                heads.extend(v.to_le_bytes());
            }
            heads.extend([0; 12]);
        }
        let mut zone = preset_zone.to_vec();
        zone.push((INSTRUMENT, 0));
        let (pbag, pgen) = bags(&vec![&zone[..]; presets.len()]);
        let (ibag, igen) = bags(instrument);
        let mut inst = Vec::new();
        for bag in [0, instrument.len() as u16] {
            inst.extend([b'i'; 20]);
            inst.extend(bag.to_le_bytes());
        }
        let (mut smpl, mut shdr) = (Vec::new(), Vec::new());
        for wave in waves {
            let start = (smpl.len() / 2) as u32;
            smpl.extend(wave.pcm.iter().flat_map(|v| v.to_le_bytes()));
            let end = (smpl.len() / 2) as u32;
            shdr.extend([b's'; 20]);
            for v in [
                start,
                end,
                start + wave.loops.0,
                start + wave.loops.1,
                44_100,
            ] {
                shdr.extend(v.to_le_bytes());
            }
            shdr.extend([wave.key, 0, 0, 0, 1, 0]);
        }
        shdr.extend([0; 46]);
        let mut sound = b"sdta".to_vec();
        sound.extend(chunk(b"smpl", &smpl));
        let mut records = b"pdta".to_vec();
        for (name, data) in [
            (b"phdr", &heads),
            (b"pbag", &pbag),
            (b"pgen", &pgen),
            (b"inst", &inst),
            (b"ibag", &ibag),
            (b"igen", &igen),
            (b"shdr", &shdr),
        ] {
            records.extend(chunk(name, data));
        }
        let mut body = b"sfbk".to_vec();
        body.extend(chunk(b"LIST", &sound));
        body.extend(chunk(b"LIST", &records));
        chunk(b"RIFF", &body)
    }
}

#[cfg(test)]
mod tests {
    use super::generator::*;
    use super::*;

    fn keys(low: u8, high: u8) -> (usize, i16) {
        (KEYS, i16::from_le_bytes([low, high]))
    }

    fn two_zones() -> Vec<u8> {
        let wave = |pcm| build::Wave {
            pcm,
            loops: (1, 3),
            key: 60,
        };
        build::bank(
            &[(0, 0), (0, 5)],
            &[(ATTENUATION, 10), (SAMPLE_MODES, 1)],
            &[
                &[(ATTENUATION, 30), (PAN, 100)],
                &[keys(0, 59), (PAN, -100), (SAMPLE, 0)],
                &[keys(60, 127), (SAMPLE, 1)],
            ],
            &[wave(&[1, 2, 3, 4]), wave(&[5, 6, 7, 8, 9])],
        )
    }

    #[test]
    fn zones_choose_samples_and_add_settings() {
        let font = SoundFont::new(two_zones(), None).unwrap();
        assert!(font.has_preset(0, 5) && !font.has_preset(0, 1));
        assert!(font.regions(0, 1, 60, 100).is_empty());
        let low = &font.regions(0, 5, 59, 100)[..];
        assert_eq!(low.len(), 1);
        assert_eq!(low[0].pcm[..], [1, 2, 3, 4]);
        assert_eq!(low[0].generators[PAN], -100);
        assert_eq!(low[0].generators[ATTENUATION], 40);
        let high = &font.regions(0, 5, 60, 100)[0];
        assert_eq!(high.pcm[..], [5, 6, 7, 8, 9]);
        assert_eq!((high.loop_start, high.loop_end), (1, 3));
        assert_eq!(high.generators[PAN], 100);
        assert_eq!(high.generators[SCALE_TUNING], 100);
        // Only the instrument chooses this
        assert_eq!(high.generators[SAMPLE_MODES], 0);
    }

    #[test]
    fn damaged_files_are_errors() {
        let file = two_zones();
        assert_eq!(
            SoundFont::new(vec![0; 100], None).unwrap_err(),
            Error::NotASoundFont
        );
        for length in 0..file.len() {
            assert!(SoundFont::new(file[..length].to_vec(), None).is_err());
        }
        for at in 12..file.len() {
            let mut file = file.clone();
            file[at] ^= 0xFF;
            // Whatever comes out, playing it must not panic
            if let Ok(font) = SoundFont::new(file, None) {
                font.regions(0, 0, 60, 100);
            }
        }
    }
}

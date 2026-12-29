//! CDs in CHD files, the compressed images of MAME
//!
//! A CHD is cut into hunks that are compressed one by one, so a sector is unpacked when it
//! is read. The `chd` crate (BSD-3-Clause) does that. This file knows how a CD is laid out in
//! the unpacked data:
//!
//! - Every sector is a frame of 2352 bytes and 96 of subcode, whatever its type. A type with
//!   fewer bytes is at the start of the frame. The subcode is not used.
//! - The samples of audio tracks are big-endian.
//! - Every track is filled up to a multiple of 4 frames.
//! - A text for each track has its type and length. The pregap is only in the file if its
//!   type starts with `V`. A postgap never is.
//!
//! Source: `cdrom.h` and `chd.h` of libchdr (BSD-3-Clause),
//! <https://github.com/rtissera/libchdr>.

use super::disc::{Disc, DiscError, SectorSource, Track, TrackKind};
use super::sector::RAW_SECTOR_SIZE;
use chd::header::Header;
use chd::metadata::{KnownMetadata, Metadata};
use chd::Chd;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

pub(super) const SIGNATURE: [u8; 8] = *b"MComprHD";

/// A sector and its subcode
const FRAME_SIZE: usize = RAW_SECTOR_SIZE + 96;
/// Tracks are filled up to a multiple of this
const TRACK_FRAMES: u32 = 4;
/// 100 minutes and room for the fill of 99 tracks. A damaged file gets no memory for more.
const MAX_FRAMES: u32 = 100 * 60 * 75 + 99 * TRACK_FRAMES;
/// As much as a file can have. `chdman` uses 8.
const MAX_HUNK_FRAMES: usize = 512;
/// A game plays music and reads data by turns.
const CACHED_HUNKS: usize = 4;

/// The disc in a CHD file
pub(super) fn open(source: Box<dyn SectorSource>) -> Result<Disc, DiscError> {
    let mut stream = Stream { source, at: 0 };
    let header = checked(|| Header::try_read_header(&mut stream)).map_err(failed)?;
    if header.has_parent() {
        return Err(invalid("the CHD file only has the changes to another one"));
    }
    let hunk_size = header.hunk_size() as usize;
    let hunk_frames = hunk_size / FRAME_SIZE;
    let is_cd = hunk_size.is_multiple_of(FRAME_SIZE)
        && (1..=MAX_HUNK_FRAMES).contains(&hunk_frames)
        && u64::from(header.hunk_count()) * hunk_frames as u64
            <= u64::from(MAX_FRAMES) + hunk_frames as u64;
    if !is_cd {
        return Err(invalid("the CHD file is not a CD"));
    }
    let mut chd = checked(|| Chd::open(stream, None)).map_err(failed)?;
    let metadata: Vec<Metadata> = checked(|| chd.metadata_refs().try_into()).map_err(failed)?;
    let layout = tracks(&metadata)?;
    let frames = chd.header().hunk_count() * hunk_frames as u32;
    let file = Arc::new(Mutex::new(Hunks {
        chd,
        frames: hunk_frames,
        packed: Vec::new(),
        cached: Vec::new(),
    }));

    let mut tracks = Vec::new();
    let mut sources: Vec<Box<dyn SectorSource>> = Vec::new();
    let (mut in_file, mut on_disc) = (0, 0);
    for track in layout {
        if track.frames > frames - in_file {
            return Err(invalid("the CHD file ends before its last track"));
        }
        let start = on_disc + track.pregap;
        // The part in the file starts with the pregap or after it.
        let file_first = if track.has_pregap { on_disc } else { start };
        let file_end = file_first + track.frames;
        if file_end < start {
            return Err(invalid(
                "a track of the CHD file is shorter than its pregap",
            ));
        }
        tracks.push(Track {
            number: track.number,
            kind: track.kind,
            sector_size: track.sector_size,
            pregap_start: on_disc,
            start,
            end: file_end + track.postgap,
            source: sources.len(),
            file_base: file_first,
            file_first,
        });
        sources.push(Box::new(TrackSource {
            file: file.clone(),
            first: in_file,
            frames: track.frames,
            sector_size: track.sector_size,
            is_audio: track.kind == TrackKind::Audio,
        }));
        in_file = (in_file + track.frames.next_multiple_of(TRACK_FRAMES)).min(frames);
        on_disc = file_end + track.postgap;
    }
    Disc::validate(tracks, sources)
}

/// Version 0.4.0 of the crate panics when some parts of a file are damaged.
fn checked<T>(read: impl FnOnce() -> Result<T, chd::Error>) -> Result<T, chd::Error> {
    // What was being read is not used after an error, or is read again from its start.
    catch_unwind(AssertUnwindSafe(read)).unwrap_or(Err(chd::Error::InvalidData))
}

fn invalid(reason: &str) -> DiscError {
    DiscError::Invalid(reason.into())
}

fn failed(error: chd::Error) -> DiscError {
    DiscError::Invalid(format!("the CHD file cannot be read: {error}"))
}

/// What the file says about a track
#[derive(Debug, PartialEq, Eq)]
struct Layout {
    number: u8,
    kind: TrackKind,
    sector_size: usize,
    /// In the file, with the pregap if it is there
    frames: u32,
    pregap: u32,
    has_pregap: bool,
    postgap: u32,
}

fn tracks(metadata: &[Metadata]) -> Result<Vec<Layout>, DiscError> {
    let has = |tags: &[KnownMetadata]| {
        let mut all = metadata.iter();
        all.any(|entry| tags.iter().any(|&tag| tag as u32 == entry.metatag))
    };
    let is_track = |entry: &&Metadata| {
        [KnownMetadata::CdRomTrack, KnownMetadata::CdRomTrack2]
            .iter()
            .any(|&tag| tag as u32 == entry.metatag)
    };
    let texts = metadata.iter().filter(is_track);
    let texts = texts.map(|entry| String::from_utf8_lossy(&entry.value));
    let mut tracks = texts
        .map(|text| track(text.trim_end_matches('\0')))
        .collect::<Result<Vec<_>, _>>()?;
    tracks.sort_by_key(|track| track.number);
    if !tracks.is_empty() {
        return Ok(tracks);
    }
    Err(invalid(
        if has(&[KnownMetadata::GdRomTrack, KnownMetadata::GdRomOld]) {
            "the CHD file is a GD-ROM, which none of the systems can read"
        } else if has(&[KnownMetadata::CdRomOld]) {
            "the CHD file is of an old kind. `chdman copy` makes a new one of it"
        } else {
            "the CHD file is not a CD"
        },
    ))
}

/// Read `TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:100 PREGAP:0 …`.
fn track(text: &str) -> Result<Layout, DiscError> {
    let field = |name: &str| {
        let mut fields = text.split_ascii_whitespace();
        fields.find_map(|field| field.strip_prefix(name)?.strip_prefix(':'))
    };
    let damaged = || DiscError::Invalid(format!("unknown track in the CHD file: {text}"));
    let number = |name: &str| match field(name) {
        Some(value) => value.parse().ok().filter(|&frames| frames <= MAX_FRAMES),
        None => Some(0),
    };
    let kind = field("TYPE").ok_or_else(damaged)?;
    let (kind, sector_size) = match kind {
        "AUDIO" => (TrackKind::Audio, RAW_SECTOR_SIZE),
        "MODE1" => (TrackKind::Mode1, 2048),
        "MODE1_RAW" => (TrackKind::Mode1, RAW_SECTOR_SIZE),
        "MODE2" | "MODE2_FORM_MIX" => (TrackKind::Mode2, 2336),
        "MODE2_FORM1" => (TrackKind::Mode2, 2048),
        "MODE2_RAW" => (TrackKind::Mode2, RAW_SECTOR_SIZE),
        _ => return Err(damaged()),
    };
    let track = field("TRACK").and_then(|value| value.parse().ok());
    Ok(Layout {
        number: track
            .filter(|number| (1..=99).contains(number))
            .ok_or_else(damaged)?,
        kind,
        sector_size,
        frames: number("FRAMES").ok_or_else(damaged)?,
        pregap: number("PREGAP").ok_or_else(damaged)?,
        has_pregap: field("PGTYPE").is_some_and(|kind| kind.starts_with('V')),
        postgap: number("POSTGAP").ok_or_else(damaged)?,
    })
}

/// A source as the stream that the `chd` crate reads
struct Stream {
    source: Box<dyn SectorSource>,
    at: u64,
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.source.len().saturating_sub(self.at);
        let count = left.min(buf.len() as u64) as usize;
        self.source.read_at(self.at, &mut buf[..count])?;
        self.at += count as u64;
        Ok(count)
    }
}

impl Seek for Stream {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let (from, by) = match to {
            SeekFrom::Start(at) => (at, 0),
            SeekFrom::Current(by) => (self.at, by),
            SeekFrom::End(by) => (self.source.len(), by),
        };
        let at = from.checked_add_signed(by);
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

struct Hunks {
    chd: Chd<Stream>,
    /// In a hunk
    frames: usize,
    /// Memory for a hunk that is not unpacked yet
    packed: Vec<u8>,
    /// Number and data of the last hunks, the newest first
    cached: Vec<(u32, Vec<u8>)>,
}

impl Hunks {
    fn frame(&mut self, frame: u32) -> io::Result<&[u8]> {
        let hunk = frame / self.frames as u32;
        let start = frame as usize % self.frames * FRAME_SIZE;
        match self.cached.iter().position(|(number, _)| *number == hunk) {
            Some(place) => self.cached[..=place].rotate_right(1),
            None => {
                let mut data = match self.cached.len() {
                    CACHED_HUNKS => self.cached.pop().unwrap_or_default().1,
                    _ => self.chd.get_hunksized_buffer(),
                };
                let (chd, packed) = (&mut self.chd, &mut self.packed);
                checked(|| chd.hunk(hunk)?.read_hunk_in(packed, &mut data))
                    .map_err(|e| io::Error::other(e.to_string()))?;
                self.cached.insert(0, (hunk, data));
            }
        }
        Ok(&self.cached[0].1[start..start + FRAME_SIZE])
    }
}

/// The sectors of a track, one after the other and without subcode
struct TrackSource {
    file: Arc<Mutex<Hunks>>,
    /// In the frames of the file
    first: u32,
    frames: u32,
    sector_size: usize,
    is_audio: bool,
}

impl SectorSource for TrackSource {
    fn len(&self) -> u64 {
        u64::from(self.frames) * self.sector_size as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        buf.fill(0);
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let (mut at, mut buf) = (offset, buf);
        while !buf.is_empty() && at < self.len() {
            let sector = (at / self.sector_size as u64) as u32;
            let start = (at % self.sector_size as u64) as usize;
            let count = buf.len().min(self.sector_size - start);
            let data = &file.frame(self.first + sector)?[..self.sector_size];
            let (part, rest) = buf.split_at_mut(count);
            for (i, byte) in part.iter_mut().enumerate() {
                // The other byte of the same sample
                *byte = data[(start + i) ^ usize::from(self.is_audio)];
            }
            at += count as u64;
            buf = rest;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optical::AUDIO_FRAMES;

    /// The files of `chdman`, see `test_roms/chd/build.py`
    const MIXED: [(&str, &[u8]); 3] = [
        (
            "default",
            include_bytes!("../../../../test_roms/chd/mixed-default.chd"),
        ),
        (
            "deflate",
            include_bytes!("../../../../test_roms/chd/mixed-deflate.chd"),
        ),
        (
            "zstd",
            include_bytes!("../../../../test_roms/chd/mixed-zstd.chd"),
        ),
    ];
    const AUDIO: &[u8] = include_bytes!("../../../../test_roms/chd/audio.chd");

    /// The same as `cooked` in the script
    fn cooked(track: u32, sectors: u32, size: usize) -> Vec<u8> {
        let mut data = Vec::new();
        for sector in 0..sectors {
            let mut value = track * 256 + sector;
            let end = data.len() + size;
            data.extend((0..64).map(|_| {
                value = value.wrapping_mul(1_103_515_245).wrapping_add(12345) & 0x7FFF_FFFF;
                (value >> 16) as u8
            }));
            data.resize(end, 0);
        }
        data
    }

    /// The same as `sound` in the script
    fn sound(track: i32, sectors: i32) -> Vec<u8> {
        let frames = 0..sectors * AUDIO_FRAMES as i32;
        let samples = frames.flat_map(|i| {
            [
                (i * 7 + track * 1000) % 20000 - 10000,
                5000 - i.rem_euclid(9000),
            ]
        });
        samples
            .flat_map(|sample| (sample as i16).to_le_bytes())
            .collect()
    }

    fn mixed_from_cue() -> Disc {
        let sheet = "FILE 1 BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n\
            FILE 2 BINARY\nTRACK 02 AUDIO\nINDEX 00 00:00:00\nINDEX 01 00:00:03\n\
            FILE 3 BINARY\nTRACK 03 AUDIO\nPREGAP 00:00:05\nINDEX 01 00:00:00\n\
            FILE 4 BINARY\nTRACK 04 MODE2/2336\nINDEX 01 00:00:00\n";
        Disc::from_cue(sheet, |name| {
            Ok(Box::new(match name {
                "1" => cooked(1, 9, 2048),
                "2" => sound(2, 13),
                "3" => sound(3, 6),
                _ => cooked(4, 10, 2336),
            }))
        })
        .unwrap()
    }

    #[test]
    fn the_sectors_are_those_of_the_cue_sheet() {
        let expected = mixed_from_cue();
        assert_eq!(expected.leadout(), 9 + 13 + 5 + 6 + 10);
        for (name, file) in MIXED {
            let disc = Disc::from_image(Box::new(file.to_vec())).unwrap();
            let places = |disc: &Disc| -> Vec<_> {
                let tracks = disc.tracks().iter();
                tracks
                    .map(|t| (t.number, t.kind, t.sector_size, t.pregap_start, t.start))
                    .collect()
            };
            assert_eq!(places(&disc), places(&expected), "{name}");
            assert_eq!(disc.leadout(), expected.leadout(), "{name}");
            // Forwards, and then with jumps to hunks that were left
            for lba in (0..disc.leadout()).chain((0..disc.leadout()).map(|i| i * 17 % 43)) {
                let sector = disc.read_sector(lba).unwrap();
                assert!(
                    sector.0 == expected.read_sector(lba).unwrap().0,
                    "{name} {lba}"
                );
                assert_eq!(disc.read_audio(lba), expected.read_audio(lba));
            }
        }
    }

    #[test]
    fn parts_of_sectors() {
        let disc = Disc::from_image(Box::new(AUDIO.to_vec())).unwrap();
        assert_eq!(disc.leadout(), 26);
        let header = "FILE 1 BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n";
        let expected = Disc::from_cue(header, |_| Ok(Box::new(sound(1, 26)))).unwrap();
        for lba in 0..27 {
            assert_eq!(disc.read_audio(lba), expected.read_audio(lba));
        }
        let all = sound(1, 26);
        let source = &disc.sources[0];
        assert_eq!(source.len(), all.len() as u64);
        for (start, count) in [(1, 3), (2351, 2), (2000, 5000), (all.len() - 3, 3)] {
            let mut part = vec![1; count];
            source.read_at(start as u64, &mut part).unwrap();
            assert_eq!(part, all[start..start + count]);
        }
        // Past the end
        let mut part = [1; 4];
        source.read_at(all.len() as u64 - 2, &mut part).unwrap();
        assert_eq!(part, [all[all.len() - 2], all[all.len() - 1], 0, 0]);
    }

    /// Whatever is wrong with a file, it is an error or a sector and never a panic.
    #[test]
    fn damaged_files() {
        let read = |file: Vec<u8>| {
            if let Ok(disc) = Disc::from_image(Box::new(file)) {
                (0..disc.leadout().min(50)).for_each(|lba| drop(disc.read_sector(lba)));
            }
        };
        for i in 0..AUDIO.len() {
            for change in [0xFF, 0x80, 1] {
                let mut file = AUDIO.to_vec();
                file[i] ^= change;
                read(file);
            }
            if i >= SIGNATURE.len() {
                assert!(Disc::from_image(Box::new(AUDIO[..i].to_vec())).is_err());
            }
        }
        // More hunks and larger ones than a disc has
        for (at, value) in [(32, 0x7F), (56, 0x7F), (56, 0)] {
            let mut file = AUDIO.to_vec();
            file[at] = value;
            if value == 0 {
                file[56..60].fill(0);
            }
            assert!(Disc::from_image(Box::new(file)).is_err());
        }
    }

    #[test]
    fn other_kinds_of_chd() {
        let entry = |tag: KnownMetadata, text: &str| Metadata {
            metatag: tag as u32,
            value: text.as_bytes().to_vec(),
            flags: 1,
            index: 0,
            length: text.len() as u32,
        };
        let error = |entries: &[Metadata]| tracks(entries).unwrap_err().to_string();
        assert!(error(&[]).contains("not a CD"));
        assert!(error(&[entry(KnownMetadata::HardDisk, "CYLS:1")]).contains("not a CD"));
        assert!(error(&[entry(KnownMetadata::GdRomTrack, "TRACK:1")]).contains("GD-ROM"));
        assert!(error(&[entry(KnownMetadata::CdRomOld, "")]).contains("old kind"));

        // The first form has no pregaps.
        let first = "TRACK:1 TYPE:MODE2_RAW SUBTYPE:RW FRAMES:300\0";
        let found = tracks(&[entry(KnownMetadata::CdRomTrack, first)]).unwrap();
        let expected = Layout {
            number: 1,
            kind: TrackKind::Mode2,
            sector_size: 2352,
            frames: 300,
            pregap: 0,
            has_pregap: false,
            postgap: 0,
        };
        assert_eq!(found, [expected]);
        for text in [
            "TRACK:0 TYPE:AUDIO FRAMES:1",
            "TRACK:1 TYPE:VIDEO FRAMES:1",
            "TRACK:1 TYPE:AUDIO FRAMES:4000000000",
            "TRACK:1 TYPE:AUDIO FRAMES:-1",
            "TRACK:1 TYPE:AUDIO FRAMES:1 PREGAP:x",
            "",
        ] {
            assert!(track(text).is_err(), "{text}");
        }
    }
}

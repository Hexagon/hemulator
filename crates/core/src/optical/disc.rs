//! A CD built from track files, with a table of contents.
//!
//! LBA 0 is absolute MSF 00:02:00 (the start of track 1's data). Sectors
//! are returned as raw 2352-byte sectors; tracks stored with 2048 or 2336
//! bytes per sector get a synthesized sync, header (and for Mode 1, EDC/ECC).

use super::chd;
use super::cue::{CueSheet, CueTrackMode};
use super::msf::Msf;
use super::sector::{RawSector, AUDIO_FRAMES, RAW_SECTOR_SIZE, SYNC};
use super::wav;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

/// Random-access storage for a track file.
pub trait SectorSource: Send + Sync {
    /// Length in bytes.
    fn len(&self) -> u64;
    /// Returns true if the source is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Read `buf.len()` bytes at `offset`. Bytes past the end read as 0.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()>;
}

impl SectorSource for Vec<u8> {
    fn len(&self) -> u64 {
        self.len() as u64
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        buf.fill(0);
        let start = (offset as usize).min(self.len());
        let end = (start + buf.len()).min(self.len());
        buf[..end - start].copy_from_slice(&self[start..end]);
        Ok(())
    }
}

impl SectorSource for Arc<Vec<u8>> {
    fn len(&self) -> u64 {
        self.as_slice().len() as u64
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.as_ref().read_at(offset, buf)
    }
}

/// A track file read from disk on demand.
pub struct FileSource {
    file: Mutex<std::fs::File>,
    len: u64,
}

impl FileSource {
    pub fn open(path: &std::path::Path) -> std::io::Result<Self> {
        Self::new(std::fs::File::open(path)?)
    }

    /// Read a file that is open already, such as a temporary one.
    pub fn new(file: std::fs::File) -> std::io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self {
            file: Mutex::new(file),
            len,
        })
    }
}

impl SectorSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        buf.fill(0);
        if offset >= self.len {
            return Ok(());
        }
        let n = ((self.len - offset) as usize).min(buf.len());
        let mut f = self.file.lock().unwrap_or_else(|e| e.into_inner());
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(&mut buf[..n])
    }
}

/// Track content type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Mode1,
    Mode2,
}

impl TrackKind {
    pub fn is_data(self) -> bool {
        self != TrackKind::Audio
    }
}

/// One track on the disc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    /// Track number (1-99).
    pub number: u8,
    pub kind: TrackKind,
    /// Bytes per sector in the source file (2048, 2336 or 2352).
    pub sector_size: usize,
    /// First LBA of the track including its pregap (INDEX 00 / PREGAP).
    pub pregap_start: u32,
    /// LBA of INDEX 01 (the track start in the TOC).
    pub start: u32,
    /// First LBA after the track.
    pub end: u32,
    /// Index into the disc's sources.
    source: usize,
    /// LBA that corresponds to byte 0 of the source file.
    file_base: u32,
    /// First LBA stored in the file (earlier pregap sectors are generated).
    file_first: u32,
}

impl Track {
    /// Track length in sectors from INDEX 01.
    pub fn length(&self) -> u32 {
        self.end - self.start
    }
}

/// Subchannel Q position data for a sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubQ {
    pub track: u8,
    /// 0 in the pregap, 1 in the track.
    pub index: u8,
    /// Position relative to INDEX 01 (counting down in the pregap).
    pub relative: Msf,
    /// Absolute position.
    pub absolute: Msf,
    /// Control nibble: 4 = data track, 0 = audio.
    pub control: u8,
}

/// Disc image errors.
#[derive(Debug)]
pub enum DiscError {
    Cue(super::cue::CueError),
    Io(String),
    Invalid(String),
}

impl std::fmt::Display for DiscError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DiscError::Cue(e) => write!(f, "{e}"),
            DiscError::Io(e) => write!(f, "I/O error: {e}"),
            DiscError::Invalid(e) => write!(f, "invalid disc image: {e}"),
        }
    }
}

impl std::error::Error for DiscError {}

/// Files that people take for images of discs. Any other file may be an ISO.
const OTHER_FORMATS: [(&[u8], &str); 4] = [
    (b"PK\x03\x04", "a zip archive"),
    (b"7z\xBC\xAF\x27\x1C", "a 7z archive"),
    (b"Rar!\x1A\x07", "a RAR archive"),
    (b"CISO", "a CSO file, which is not supported"),
];

/// A track for [`Disc::from_tracks`]. Lengths are in sectors.
pub(super) struct TrackPart {
    pub number: u8,
    pub kind: TrackKind,
    pub sector_size: usize,
    /// Pregap that `source` does not have
    pub generated_pregap: u32,
    /// Pregap at the start of `source`
    pub stored_pregap: u32,
    /// Not in `source`
    pub postgap: u32,
    pub source: Box<dyn SectorSource>,
}

/// A CD image.
pub struct Disc {
    tracks: Vec<Track>,
    sources: Vec<Box<dyn SectorSource>>,
}

impl std::fmt::Debug for Disc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Disc")
            .field("tracks", &self.tracks)
            .finish()
    }
}

impl Disc {
    /// Build a disc from a CUE sheet; `open` returns the data for each FILE name.
    pub fn from_cue(
        text: &str,
        mut open: impl FnMut(&str) -> std::io::Result<Box<dyn SectorSource>>,
    ) -> Result<Self, DiscError> {
        let sheet = CueSheet::parse(text).map_err(DiscError::Cue)?;
        let mut tracks = Vec::new();
        let mut sources: Vec<Box<dyn SectorSource>> = Vec::new();
        // LBA of the next free position on the disc
        let mut disc_pos: u32 = 0;
        for file in &sheet.files {
            if file.tracks.is_empty() {
                continue;
            }
            let src = open(&file.name).map_err(|e| DiscError::Io(format!("{}: {e}", file.name)))?;
            let src = if file.file_type.eq_ignore_ascii_case("WAVE") {
                wav::samples(src).map_err(|e| DiscError::Io(format!("{}: {e}", file.name)))?
            } else {
                src
            };
            let sector_size = file.tracks[0].mode.sector_size() as u64;
            let file_sectors = src.len().div_ceil(sector_size) as u32;
            let source = sources.len();
            sources.push(src);
            let mut file_base = disc_pos;
            let first_new = tracks.len();
            for t in &file.tracks {
                let pregap = t.pregap.map(|m| m.to_sectors()).unwrap_or(0);
                file_base += pregap;
                let idx1 = t.index(1).unwrap().to_sectors();
                let idx0 = t.index(0).map(|m| m.to_sectors()).unwrap_or(idx1);
                let (kind, size) = match t.mode {
                    CueTrackMode::Audio => (TrackKind::Audio, 2352),
                    CueTrackMode::Mode1(n) => (TrackKind::Mode1, n),
                    CueTrackMode::Mode2(n) => (TrackKind::Mode2, n),
                };
                tracks.push(Track {
                    number: t.number,
                    kind,
                    sector_size: size,
                    pregap_start: file_base + idx0 - pregap,
                    start: file_base + idx1,
                    end: 0,
                    source,
                    file_base,
                    file_first: file_base + idx0,
                });
            }
            let file_end = file_base + file_sectors;
            // Each track ends where the next one's pregap begins
            for i in first_new..tracks.len() {
                tracks[i].end = if i + 1 < tracks.len() {
                    tracks[i + 1].pregap_start
                } else {
                    file_end
                };
            }
            // POSTGAP extends the track with generated sectors
            for (i, t) in file.tracks.iter().enumerate() {
                if let Some(pg) = t.postgap {
                    let n = pg.to_sectors();
                    let idx = first_new + i;
                    tracks[idx].end += n;
                    for later in tracks.iter_mut().skip(idx + 1) {
                        later.pregap_start += n;
                        later.start += n;
                        later.end += n;
                        later.file_base += n;
                        later.file_first += n;
                    }
                }
            }
            disc_pos = tracks.last().map(|t| t.end).unwrap_or(file_end);
        }
        Self::validate(tracks, sources)
    }

    /// A single raw (2352 bytes/sector) data track, e.g. a lone .bin file.
    pub fn from_raw_bin(source: Box<dyn SectorSource>) -> Result<Self, DiscError> {
        let mut first = [0u8; RAW_SECTOR_SIZE];
        source
            .read_at(0, &mut first)
            .map_err(|e| DiscError::Io(e.to_string()))?;
        let kind = if first[..12] == SYNC && first[15] == 1 {
            TrackKind::Mode1
        } else if first[..12] == SYNC {
            TrackKind::Mode2
        } else {
            TrackKind::Audio
        };
        let sectors = source.len().div_ceil(RAW_SECTOR_SIZE as u64) as u32;
        Self::single(kind, RAW_SECTOR_SIZE, sectors, source)
    }

    /// A single 2048 bytes/sector Mode 1 track (an .iso file).
    pub fn from_iso(source: Box<dyn SectorSource>) -> Result<Self, DiscError> {
        let sectors = source.len().div_ceil(2048) as u32;
        Self::single(TrackKind::Mode1, 2048, sectors, source)
    }

    /// Guess the format of a single image file: a CHD file by its signature, raw
    /// 2352-byte sectors if the file starts with a sync pattern, otherwise a
    /// 2048-byte ISO. Fails if the file is clearly something else.
    pub fn from_image(source: Box<dyn SectorSource>) -> Result<Self, DiscError> {
        let mut head = [0u8; 12];
        source
            .read_at(0, &mut head)
            .map_err(|e| DiscError::Io(e.to_string()))?;
        if chd::is_chd(&head) {
            return chd::open(source);
        }
        if let Some((_, name)) = OTHER_FORMATS.iter().find(|(id, _)| head.starts_with(id)) {
            return Err(DiscError::Invalid(format!("this is {name}")));
        }
        if head == SYNC
            || source.len().is_multiple_of(RAW_SECTOR_SIZE as u64)
                && !source.len().is_multiple_of(2048)
        {
            return Self::from_raw_bin(source);
        }
        let is_whole = !source.is_empty() && source.len().is_multiple_of(2048);
        let disc = Self::from_iso(source)?;
        // Some images are cut off or have something after the last sector. Then the file
        // system has to tell that it is a disc.
        let has_volume = || {
            let sector = disc.read_data(16);
            sector.is_ok_and(|data| data[1..6] == *b"CD001")
        };
        if !is_whole && !has_volume() {
            return Err(DiscError::Invalid("this is not an image of a disc".into()));
        }
        Ok(disc)
    }

    /// Build a disc from tracks that each have a source of their own. A pregap that is not
    /// in the source is generated.
    pub(super) fn from_tracks(parts: Vec<TrackPart>) -> Result<Self, DiscError> {
        let mut tracks = Vec::new();
        let mut sources = Vec::new();
        let mut position = 0;
        for part in parts {
            let stored = (part.source.len() / part.sector_size as u64) as u32;
            let file_base = position + part.generated_pregap;
            tracks.push(Track {
                number: part.number,
                kind: part.kind,
                sector_size: part.sector_size,
                pregap_start: position,
                start: file_base + part.stored_pregap,
                end: file_base + stored + part.postgap,
                source: sources.len(),
                file_base,
                file_first: file_base,
            });
            sources.push(part.source);
            position = file_base + stored + part.postgap;
        }
        Self::validate(tracks, sources)
    }

    /// Open a disc image from a path (.cue, .chd, .bin, .img or .iso). CUE files
    /// are resolved relative to the CUE sheet's directory.
    pub fn open(path: &std::path::Path) -> Result<Self, DiscError> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "cue" {
            let text = std::fs::read_to_string(path).map_err(|e| DiscError::Io(e.to_string()))?;
            let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            Self::from_cue(&text, |name| {
                let p = resolve_case_insensitive(&dir, name);
                Ok(Box::new(FileSource::open(&p)?) as Box<dyn SectorSource>)
            })
        } else {
            let src = FileSource::open(path).map_err(|e| DiscError::Io(e.to_string()))?;
            Self::from_image(Box::new(src))
        }
    }

    fn single(
        kind: TrackKind,
        sector_size: usize,
        sectors: u32,
        source: Box<dyn SectorSource>,
    ) -> Result<Self, DiscError> {
        let track = Track {
            number: 1,
            kind,
            sector_size,
            pregap_start: 0,
            start: 0,
            end: sectors,
            source: 0,
            file_base: 0,
            file_first: 0,
        };
        Self::validate(vec![track], vec![source])
    }

    fn validate(
        tracks: Vec<Track>,
        sources: Vec<Box<dyn SectorSource>>,
    ) -> Result<Self, DiscError> {
        if tracks.is_empty() {
            return Err(DiscError::Invalid("no tracks".into()));
        }
        for w in tracks.windows(2) {
            if w[1].number <= w[0].number || w[1].pregap_start < w[0].start {
                return Err(DiscError::Invalid("tracks out of order".into()));
            }
        }
        Ok(Self { tracks, sources })
    }

    /// All tracks in order.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Track by number.
    pub fn track(&self, number: u8) -> Option<&Track> {
        self.tracks.iter().find(|t| t.number == number)
    }

    pub fn first_track(&self) -> u8 {
        self.tracks[0].number
    }

    pub fn last_track(&self) -> u8 {
        self.tracks[self.tracks.len() - 1].number
    }

    /// Lead-out start LBA (end of the last track).
    pub fn leadout(&self) -> u32 {
        self.tracks[self.tracks.len() - 1].end
    }

    /// Track containing `lba` (pregap included).
    pub fn track_at(&self, lba: u32) -> Option<&Track> {
        self.tracks
            .iter()
            .find(|t| lba >= t.pregap_start && lba < t.end)
    }

    /// Read a raw sector. Positions in a generated pregap/postgap or past the
    /// lead-out return an empty sector of the track's type.
    pub fn read_sector(&self, lba: u32) -> std::io::Result<RawSector> {
        let msf = Msf::from_lba(lba);
        let Some(track) = self.track_at(lba) else {
            return Ok(RawSector::mode1(msf, &[]));
        };
        let in_file = lba >= track.file_first
            && (lba - track.file_base) as u64 * (track.sector_size as u64)
                < self.sources[track.source].len();
        if !in_file {
            return Ok(match track.kind {
                TrackKind::Audio => RawSector::default(),
                TrackKind::Mode1 => RawSector::mode1(msf, &[]),
                TrackKind::Mode2 => RawSector::mode2_form1(msf, [0; 4], &[]),
            });
        }
        let offset = (lba - track.file_base) as u64 * track.sector_size as u64;
        let src = &self.sources[track.source];
        Ok(match (track.kind, track.sector_size) {
            (_, RAW_SECTOR_SIZE) => {
                let mut s = RawSector::default();
                src.read_at(offset, &mut s.0)?;
                // Some images leave out sync and header. A burner writes them.
                if track.kind.is_data() && !s.has_sync() {
                    let mode = if track.kind == TrackKind::Mode2 { 2 } else { 1 };
                    s.set_header(msf, mode);
                }
                s
            }
            (TrackKind::Mode2, 2336) => {
                let mut s = RawSector::default();
                s.set_header(msf, 2);
                src.read_at(offset, &mut s.0[16..])?;
                s
            }
            _ => {
                let mut data = vec![0u8; track.sector_size.min(2048)];
                src.read_at(offset, &mut data)?;
                if track.kind == TrackKind::Mode2 {
                    RawSector::mode2_form1(msf, [0, 0, 0x08, 0], &data)
                } else {
                    RawSector::mode1(msf, &data)
                }
            }
        })
    }

    /// Read the 2048-byte user data of a data sector.
    pub fn read_data(&self, lba: u32) -> std::io::Result<Vec<u8>> {
        let s = self.read_sector(lba)?;
        let d = s.user_data();
        Ok(d[..d.len().min(2048)].to_vec())
    }

    /// Read the stereo frames of an audio sector. Data, and positions that are not on
    /// the disc, are silent.
    pub fn read_audio(&self, lba: u32) -> Vec<[i16; 2]> {
        let is_audio = |track: &Track| !track.kind.is_data();
        let sector = match self.track_at(lba).is_some_and(is_audio) {
            true => self.read_sector(lba).ok(),
            false => None,
        };
        let Some(sector) = sector else {
            return vec![[0; 2]; AUDIO_FRAMES];
        };
        let frames = sector.0.as_chunks::<4>().0.iter();
        frames
            .map(|&[a, b, c, d]| [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])])
            .collect()
    }

    /// Subchannel Q for a position.
    pub fn subq(&self, lba: u32) -> SubQ {
        let absolute = Msf::from_lba(lba);
        match self.track_at(lba) {
            Some(t) => {
                let (index, rel) = if lba < t.start {
                    (0, t.start - lba)
                } else {
                    (1, lba - t.start)
                };
                SubQ {
                    track: t.number,
                    index,
                    relative: Msf::from_sectors(rel),
                    absolute,
                    control: if t.kind.is_data() { 4 } else { 0 },
                }
            }
            None => SubQ {
                track: 0xAA, // lead-out
                index: 1,
                relative: Msf::from_sectors(lba.saturating_sub(self.leadout())),
                absolute,
                control: 0,
            },
        }
    }
}

/// Find `name` in `dir`, ignoring case if the exact name does not exist
/// (CUE files from Windows often differ in case from the files on disk).
pub fn resolve_case_insensitive(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let exact = dir.join(name);
    if exact.exists() {
        return exact;
    }
    let file_name = std::path::Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().to_lowercase() == file_name {
                return e.path();
            }
        }
    }
    exact
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optical::sector::SectorKind;

    fn raw_image(sectors: u32, mode2: bool) -> Vec<u8> {
        let mut v = Vec::new();
        for lba in 0..sectors {
            let data = [lba as u8; 2048];
            let s = if mode2 {
                RawSector::mode2_form1(Msf::from_lba(lba), [0, 0, 8, 0], &data)
            } else {
                RawSector::mode1(Msf::from_lba(lba), &data)
            };
            v.extend_from_slice(&s.0);
        }
        v
    }

    #[test]
    fn iso_image() {
        let mut iso = vec![0u8; 2048 * 20];
        iso[2048 * 16] = 0x42;
        let disc = Disc::from_image(Box::new(iso)).unwrap();
        assert_eq!(disc.leadout(), 20);
        let s = disc.read_sector(16).unwrap();
        assert_eq!(s.kind(), SectorKind::Mode1);
        assert_eq!(s.header_msf(), Some(Msf::new(0, 2, 16)));
        assert_eq!(disc.read_data(16).unwrap()[0], 0x42);
    }

    #[test]
    fn other_files_are_not_discs() {
        let mut data = vec![0x55; 2048 * 20 + 7];
        assert!(Disc::from_image(Box::new(data.clone())).is_err());
        assert!(Disc::from_image(Box::new(Vec::new())).is_err());
        // An ISO with something after its last sector
        data[16 * 2048 + 1..][..5].copy_from_slice(b"CD001");
        assert_eq!(
            Disc::from_image(Box::new(data.clone())).unwrap().leadout(),
            21
        );
        data.truncate(2048 * 20);
        data[..4].copy_from_slice(b"PK\x03\x04");
        let error = Disc::from_image(Box::new(data)).unwrap_err().to_string();
        assert!(error.contains("zip"), "{error}");
    }

    #[test]
    fn raw_bin_image() {
        let disc = Disc::from_image(Box::new(raw_image(10, true))).unwrap();
        assert_eq!(disc.tracks()[0].kind, TrackKind::Mode2);
        assert_eq!(disc.read_data(7).unwrap()[0], 7);
        assert_eq!(disc.leadout(), 10);
    }

    #[test]
    fn cue_with_audio_track_and_pregap() {
        // Track 1: 10 data sectors; track 2 audio: INDEX 00 at 10, INDEX 01 at 12
        let mut bin = raw_image(10, true);
        bin.extend(vec![0x11u8; 2352 * 7]);
        let cue = "FILE \"x.bin\" BINARY\nTRACK 01 MODE2/2352\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 00 00:00:10\nINDEX 01 00:00:12\n";
        let disc = Disc::from_cue(cue, |_| Ok(Box::new(bin.clone()))).unwrap();
        let t2 = disc.track(2).unwrap();
        assert_eq!((t2.pregap_start, t2.start, t2.end), (10, 12, 17));
        assert_eq!(disc.track(1).unwrap().end, 10);
        assert_eq!(disc.leadout(), 17);
        let q = disc.subq(11);
        assert_eq!((q.track, q.index, q.relative), (2, 0, Msf::new(0, 0, 1)));
        let q = disc.subq(14);
        assert_eq!((q.track, q.index, q.relative), (2, 1, Msf::new(0, 0, 2)));
        assert_eq!(disc.read_sector(13).unwrap().0[0], 0x11);
    }

    #[test]
    fn multi_file_cue_with_pregap_command() {
        let data = raw_image(5, false);
        let audio = vec![0x22u8; 2352 * 4];
        let cue = "FILE a.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\nFILE b.bin BINARY\nTRACK 02 AUDIO\nPREGAP 00:00:02\nINDEX 01 00:00:00\n";
        let disc = Disc::from_cue(cue, |name| {
            Ok(Box::new(if name == "a.bin" {
                data.clone()
            } else {
                audio.clone()
            }) as Box<dyn SectorSource>)
        })
        .unwrap();
        let t2 = disc.track(2).unwrap();
        assert_eq!((t2.pregap_start, t2.start, t2.end), (5, 7, 11));
        // Generated pregap sector is silent, file data starts at INDEX 01
        assert_eq!(disc.read_sector(5).unwrap().0[100], 0);
        assert_eq!(disc.read_sector(7).unwrap().0[100], 0x22);
    }

    #[test]
    fn audio_in_wav_files() {
        let data = raw_image(5, false);
        // An unknown chunk with an odd size, and one after the samples
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        wav.extend(44_100u32.to_le_bytes());
        wav.extend(176_400u32.to_le_bytes());
        wav.extend([4, 0, 16, 0]);
        wav.extend(b"junk\x03\0\0\0abc\0data");
        wav.extend((2352u32 * 2).to_le_bytes());
        wav.extend([1, 2, 3, 0xFF].repeat(588 * 2));
        wav.extend(b"LIST\x04\0\0\0abcd");
        let cue = "FILE a.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\nFILE b.wav WAVE\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n";
        let open = |wav: &[u8]| {
            Disc::from_cue(cue, |name| {
                let file = if name == "a.bin" { &data[..] } else { wav };
                Ok(Box::new(file.to_vec()) as Box<dyn SectorSource>)
            })
        };
        let disc = open(&wav).unwrap();
        assert_eq!(disc.leadout(), 7);
        assert_eq!(disc.read_audio(5), [[0x201, -253]; AUDIO_FRAMES]);
        assert_eq!(disc.read_audio(6), [[0x201, -253]; AUDIO_FRAMES]);
        // Data and what is outside are silent
        assert_eq!(disc.read_audio(4), [[0; 2]; AUDIO_FRAMES]);
        assert_eq!(disc.read_audio(7), [[0; 2]; AUDIO_FRAMES]);

        // Raw samples with the wrong type are read as before.
        assert_eq!(open(&[0; 2352]).unwrap().leadout(), 6);
        // Not the format of a CD
        wav[24..28].copy_from_slice(&22_050u32.to_le_bytes());
        assert_eq!(open(&wav).unwrap().leadout(), 8);
    }

    #[test]
    fn raw_data_sector_without_header_gets_one() {
        // A burner writes the sync pattern and header itself, so some images
        // leave them empty.
        let mut bin = raw_image(20, true);
        bin[16 * 2352..16 * 2352 + 16].fill(0);
        let cue = "FILE x.bin BINARY\nTRACK 01 MODE2/2352\nINDEX 01 00:00:00\n";
        let disc = Disc::from_cue(cue, |_| Ok(Box::new(bin.clone()))).unwrap();
        let s = disc.read_sector(16).unwrap();
        assert_eq!(s.kind(), SectorKind::Mode2Form1);
        assert_eq!(s.header_msf(), Some(Msf::new(0, 2, 16)));
        assert_eq!(disc.read_data(16).unwrap()[0], 16);
    }
}

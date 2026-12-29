//! Discs in CHD files ("compressed hunks of data"), the compressed images of MAME.
//!
//! The `chd` crate unpacks the hunks. What is here is the layout of a CD in them: each
//! sector is a frame of 2352 bytes and 96 bytes of subcode, whatever its type is, a track
//! is filled up to a multiple of [`TRACK_PADDING`] frames, and samples have the high byte
//! first. The tracks are described by text in the metadata, see [`TrackInfo`].
//!
//! References:
//! - MAME, `src/lib/util/chd.h` and `cdrom.h` (BSD-3-Clause)
//! - The files in `test_roms/chd`, made with MAME's `chdman`

use super::disc::TrackPart;
use super::sector::RAW_SECTOR_SIZE;
use super::{Disc, DiscError, SectorSource, TrackKind};
use ::chd::header::Header;
use ::chd::metadata::{KnownMetadata, Metadata, MetadataTag};
use ::chd::Chd;
use std::cell::Cell;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

const SIGNATURE: &[u8] = b"MComprHD";
/// A sector with its subcode
const FRAME_SIZE: usize = RAW_SECTOR_SIZE + 96;
const TRACK_PADDING: u32 = 4;
/// Files have 8 frames in each. A damaged one could ask for all the memory.
const MAX_HUNK_SIZE: u32 = 4 << 20;
/// More than any CD has. Protects the sums of positions.
const MAX_FRAMES: u32 = 1_000_000;
const MAX_METADATA_SIZE: usize = 0x1000;

/// Whether a file is a CHD, by its first bytes
pub fn is_chd(data: &[u8]) -> bool {
    data.starts_with(SIGNATURE)
}

fn invalid(message: impl std::fmt::Display) -> DiscError {
    DiscError::Invalid(format!("CHD file: {message}"))
}

thread_local! {
    static IS_READING: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is in the `chd` crate. It panics on some damaged files, which is an
/// error of the file here: a panic hook that ends the program has to leave it alone.
pub fn is_reading() -> bool {
    IS_READING.get()
}

/// Call the `chd` crate.
fn guarded<T>(read: impl FnOnce() -> Result<T, ::chd::Error>) -> Result<T, String> {
    IS_READING.set(true);
    let result = catch_unwind(AssertUnwindSafe(read));
    IS_READING.set(false);
    match result {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(_) => Err("it is damaged".into()),
    }
}

/// Open the disc in a CHD file. Sectors are unpacked when they are read.
pub fn open(source: Box<dyn SectorSource>) -> Result<Disc, DiscError> {
    let mut reader = Reader {
        source,
        position: 0,
    };
    let header = guarded(|| Header::try_read_header(&mut reader)).map_err(invalid)?;
    if header.has_parent() {
        return Err(invalid("it only has the differences from another file"));
    }
    let hunk_size = header.hunk_size();
    // The list of hunks is read into memory.
    if header.hunk_count() > MAX_FRAMES {
        return Err(invalid("it is too large for a CD"));
    }
    if hunk_size == 0 || hunk_size > MAX_HUNK_SIZE {
        return Err(invalid("it is damaged"));
    }
    let mut chd = guarded(|| Chd::open(reader, None)).map_err(invalid)?;
    let infos = tracks(&mut chd)?;
    if !hunk_size.is_multiple_of(FRAME_SIZE as u32) {
        return Err(invalid("it is damaged"));
    }

    let frame_count = header.logical_bytes() / FRAME_SIZE as u64;
    let hunks = Arc::new(Mutex::new(Hunks {
        unpacked: chd.get_hunksized_buffer(),
        chd,
        number: None,
        packed: Vec::new(),
    }));
    let mut parts = Vec::new();
    let mut first_frame = 0;
    for info in infos {
        if u64::from(first_frame) + u64::from(info.frames) > frame_count {
            return Err(invalid("a track is missing"));
        }
        parts.push(TrackPart {
            number: info.number,
            kind: info.kind,
            sector_size: info.sector_size,
            generated_pregap: if info.has_pregap { 0 } else { info.pregap },
            stored_pregap: if info.has_pregap { info.pregap } else { 0 },
            postgap: info.postgap,
            source: Box::new(TrackSource {
                hunks: hunks.clone(),
                first_frame,
                frames: info.frames,
                sector_size: info.sector_size,
                is_audio: info.kind == TrackKind::Audio,
            }),
        });
        first_frame += info.frames.next_multiple_of(TRACK_PADDING);
    }
    Disc::from_tracks(parts)
}

fn tracks(chd: &mut Chd<Reader>) -> Result<Vec<TrackInfo>, DiscError> {
    let mut tracks: Vec<TrackInfo> = Vec::new();
    let refs = guarded(|| chd.metadata_refs().collect::<Result<Vec<_>, _>>());
    let refs = refs.map_err(invalid)?;
    let is = |tag: u32, known: KnownMetadata| tag == known.metatag();
    for entry in &refs {
        let tag = entry.metatag();
        if is(tag, KnownMetadata::CdRomTrack) || is(tag, KnownMetadata::CdRomTrack2) {
            let Metadata { value, .. } = guarded(|| entry.read(chd.inner())).map_err(invalid)?;
            let text = String::from_utf8_lossy(&value[..value.len().min(MAX_METADATA_SIZE)]);
            tracks.push(TrackInfo::parse(&text)?);
        }
    }
    if tracks.is_empty() {
        let has = |known| refs.iter().any(|entry| is(entry.metatag(), known));
        return Err(invalid(
            if has(KnownMetadata::GdRomTrack) || has(KnownMetadata::GdRomOld) {
                "it is a GD-ROM, not a CD"
            } else if has(KnownMetadata::HardDisk) {
                "it is a hard disk, not a CD"
            } else if has(KnownMetadata::CdRomOld) {
                "it is from an old version of MAME. Make a new one of it with chdman"
            } else {
                "it is not a CD"
            },
        ));
    }
    tracks.sort_by_key(|track| track.number);
    Ok(tracks)
}

/// A track in the metadata, such as `TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:300
/// PREGAP:150 PGTYPE:VAUDIO PGSUB:NONE POSTGAP:0`
#[derive(Debug, PartialEq)]
struct TrackInfo {
    number: u8,
    kind: TrackKind,
    sector_size: usize,
    /// Sectors in the file, with the pregap if it is there
    frames: u32,
    pregap: u32,
    has_pregap: bool,
    postgap: u32,
}

impl TrackInfo {
    fn parse(text: &str) -> Result<Self, DiscError> {
        let text = text.trim_end_matches('\0');
        let field = |name: &str| {
            let mut fields = text.split_whitespace();
            fields.find_map(|field| field.strip_prefix(name)?.strip_prefix(':'))
        };
        let damaged = || invalid(format!("unknown description of a track: {text}"));
        let count = |name: &str| match field(name) {
            Some(value) => {
                let value = value.parse().ok();
                value.filter(|&n: &u32| n <= MAX_FRAMES).ok_or_else(damaged)
            }
            // Files of older versions do not have the gaps.
            None => Ok(0),
        };
        let number = field("TRACK").and_then(|number| number.parse().ok());
        let number = number.filter(|number| (1..=99).contains(number));
        let (kind, sector_size) = match field("TYPE").ok_or_else(damaged)? {
            "MODE1" | "MODE1/2048" => (TrackKind::Mode1, 2048),
            "MODE1_RAW" | "MODE1/2352" => (TrackKind::Mode1, 2352),
            "MODE2" | "MODE2/2336" | "MODE2_FORM_MIX" => (TrackKind::Mode2, 2336),
            "MODE2_FORM1" | "MODE2/2048" => (TrackKind::Mode2, 2048),
            "MODE2_RAW" | "MODE2/2352" | "CDI/2352" => (TrackKind::Mode2, 2352),
            "AUDIO" => (TrackKind::Audio, 2352),
            other => return Err(invalid(format!("tracks of type {other} are not supported"))),
        };
        let info = Self {
            number: number.ok_or_else(damaged)?,
            kind,
            sector_size,
            frames: count("FRAMES")?,
            pregap: count("PREGAP")?,
            has_pregap: field("PGTYPE").is_some_and(|kind| kind.starts_with('V')),
            postgap: count("POSTGAP")?,
        };
        if info.frames == 0 || info.has_pregap && info.pregap >= info.frames {
            return Err(damaged());
        }
        Ok(info)
    }
}

/// The file, and the hunk that was read last. A drive reads one sector after the other.
struct Hunks {
    chd: Chd<Reader>,
    /// Which hunk is in `unpacked`
    number: Option<u32>,
    unpacked: Vec<u8>,
    packed: Vec<u8>,
}

impl Hunks {
    fn frame(&mut self, frame: u32) -> io::Result<&[u8]> {
        let per_hunk = (self.unpacked.len() / FRAME_SIZE) as u32;
        let number = frame / per_hunk;
        if self.number != Some(number) {
            self.number = None;
            let (packed, unpacked) = (&mut self.packed, &mut self.unpacked);
            guarded(|| self.chd.hunk(number)?.read_hunk_in(packed, unpacked))
                .map_err(io::Error::other)?;
            self.number = Some(number);
        }
        let start = (frame % per_hunk) as usize * FRAME_SIZE;
        Ok(&self.unpacked[start..start + FRAME_SIZE])
    }
}

/// The sectors of a track, as in a file of its own
struct TrackSource {
    hunks: Arc<Mutex<Hunks>>,
    first_frame: u32,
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
        let mut hunks = self.hunks.lock().unwrap_or_else(|e| e.into_inner());
        let size = self.sector_size as u64;
        let mut offset = offset;
        let mut left = buf;
        while !left.is_empty() && offset < self.len() {
            let frame = self.first_frame + (offset / size) as u32;
            let start = (offset % size) as usize;
            let count = (self.sector_size - start).min(left.len());
            let (now, later) = left.split_at_mut(count);
            let data = hunks.frame(frame)?;
            if self.is_audio {
                // The high byte of a sample is first.
                for (at, byte) in (start..).zip(now.iter_mut()) {
                    *byte = data[at ^ 1];
                }
            } else {
                now.copy_from_slice(&data[start..start + count]);
            }
            offset += count as u64;
            left = later;
        }
        Ok(())
    }
}

/// A source as the file that the `chd` crate reads
struct Reader {
    source: Box<dyn SectorSource>,
    position: u64,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.source.len().saturating_sub(self.position);
        let count = left.min(buf.len() as u64) as usize;
        self.source.read_at(self.position, &mut buf[..count])?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.source.len().checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optical::sector::RawSector;
    use crate::optical::Msf;

    const LZMA: &[u8] = include_bytes!("../../../../test_roms/chd/lzma.chd");
    const DEFLATE: &[u8] = include_bytes!("../../../../test_roms/chd/deflate.chd");
    const FLAC: &[u8] = include_bytes!("../../../../test_roms/chd/flac.chd");
    const ZSTD: &[u8] = include_bytes!("../../../../test_roms/chd/zstd.chd");
    const NONE: &[u8] = include_bytes!("../../../../test_roms/chd/none.chd");
    const HARD_DISK: &[u8] = include_bytes!("../../../../test_roms/chd/hard_disk.chd");

    /// All kinds of tracks and gaps, with lengths that are filled up in the file
    const SHEET: &str = "FILE \"1.bin\" BINARY
TRACK 01 MODE1/2352
INDEX 01 00:00:00
FILE \"2.bin\" BINARY
TRACK 02 MODE2/2336
INDEX 01 00:00:00
FILE \"3.bin\" BINARY
TRACK 03 AUDIO
INDEX 00 00:00:00
INDEX 01 00:00:03
FILE \"4.bin\" BINARY
TRACK 04 AUDIO
PREGAP 00:00:02
INDEX 01 00:00:00
FILE \"5.bin\" BINARY
TRACK 05 MODE1/2048
INDEX 01 00:00:00
FILE \"6.bin\" BINARY
TRACK 06 MODE2/2352
INDEX 01 00:00:00
";

    fn track_file(name: &str) -> Vec<u8> {
        // A wave with other samples in each channel, and data that differs in each sector
        let sound = |sectors: usize| {
            let samples = (0..sectors * 588).flat_map(|i| {
                let wave = ((i as f32 / 9.0).sin() * 9000.0) as i16;
                [wave, (i % 1000) as i16 - 700]
            });
            samples.flat_map(i16::to_le_bytes).collect::<Vec<u8>>()
        };
        let data = |sector: u32| {
            let mut data = [sector as u8 ^ 0xA5; 2048];
            data[..4].copy_from_slice(&(sector * 77_777).to_le_bytes());
            data
        };
        let mode2 =
            |sector| RawSector::mode2_form1(Msf::from_lba(sector), [1, 0, 8, 0], &data(sector));
        match name {
            "1.bin" => (0..10)
                .flat_map(|n| RawSector::mode1(Msf::from_lba(n), &data(n)).0)
                .collect(),
            "2.bin" => (10..17).flat_map(|n| mode2(n).0[16..].to_vec()).collect(),
            "3.bin" => sound(9),
            "4.bin" => sound(5),
            "5.bin" => (33..39).flat_map(data).collect(),
            "6.bin" => (39..44).flat_map(|n| mode2(n).0).collect(),
            _ => panic!("{name}"),
        }
    }

    fn open_data(data: &[u8]) -> Result<Disc, DiscError> {
        Disc::from_image(Box::new(data.to_vec()))
    }

    #[test]
    fn discs_are_the_same_as_their_cue_sheet() {
        let expected = Disc::from_cue(SHEET, |name| Ok(Box::new(track_file(name)))).unwrap();
        for (codec, file) in [
            ("lzma", LZMA),
            ("deflate", DEFLATE),
            ("flac", FLAC),
            ("zstd", ZSTD),
            ("none", NONE),
        ] {
            let disc = open_data(file).unwrap();
            let table = |disc: &Disc| {
                let tracks = disc.tracks().iter();
                tracks
                    .map(|t| (t.number, t.kind, t.pregap_start, t.start, t.end))
                    .collect::<Vec<_>>()
            };
            assert_eq!(table(&disc), table(&expected), "{codec}");
            // Also backwards, where no hunk is the one that was read last
            for lba in (0..disc.leadout() + 2).chain((0..disc.leadout()).rev()) {
                let sector = disc.read_sector(lba).unwrap();
                let is_same = sector.0 == expected.read_sector(lba).unwrap().0;
                assert!(is_same, "{codec}, sector {lba}");
            }
        }
    }

    #[test]
    fn other_and_damaged_files_are_errors() {
        let error = open_data(HARD_DISK).unwrap_err().to_string();
        assert!(error.contains("hard disk"), "{error}");
        assert!(open_data(SIGNATURE).is_err());
        // A file that is cut off opens or not, but does not give wrong sectors.
        for length in (0..LZMA.len()).step_by(97) {
            if let Ok(disc) = open_data(&LZMA[..length]) {
                let read = (0..disc.leadout()).map(|lba| disc.read_sector(lba));
                assert!(read.collect::<Result<Vec<_>, _>>().is_err(), "{length}");
            }
        }
        // Any byte can be wrong. The header is first, and the list of hunks last.
        let ends = (0..500).chain(DEFLATE.len() - 200..DEFLATE.len());
        for at in ends.chain((500..DEFLATE.len()).step_by(61)) {
            let mut data = DEFLATE.to_vec();
            data[at] ^= 0xFF;
            if let Ok(disc) = open_data(&data) {
                for lba in 0..disc.leadout().min(50) {
                    let _ = disc.read_sector(lba);
                }
            }
        }
    }

    #[test]
    fn descriptions_of_tracks() {
        let track = |text| TrackInfo::parse(text);
        let old = track("TRACK:1 TYPE:MODE2_RAW SUBTYPE:NONE FRAMES:300\0").unwrap();
        assert_eq!((old.kind, old.sector_size), (TrackKind::Mode2, 2352));
        assert_eq!((old.frames, old.pregap, old.postgap), (300, 0, 0));
        for text in [
            "",
            "TRACK:1 TYPE:AUDIO",
            "TRACK:0 TYPE:AUDIO FRAMES:9",
            "TRACK:1 TYPE:NEW FRAMES:9",
            "TRACK:1 TYPE:AUDIO FRAMES:4294967295",
            "TRACK:1 TYPE:AUDIO FRAMES:9 PREGAP:9 PGTYPE:VAUDIO",
        ] {
            assert!(track(text).is_err(), "{text}");
        }
    }

    /// Makes the files in `test_roms/chd` with `chdman`, see the README there.
    #[test]
    #[ignore = "writes to the repository, and needs chdman"]
    fn make_files() {
        let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_roms/chd");
        let work = std::env::temp_dir().join(format!("hemu-chd-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        let make = |command: &str, input: &str, output: &str, options: &[&str]| {
            let mut chdman = std::process::Command::new("chdman");
            chdman.current_dir(&work).args([command, "-f", "-i", input]);
            chdman.arg("-o").arg(target.join(output)).args(options);
            assert!(chdman.status().unwrap().success(), "{output}");
        };
        for number in 1..=6 {
            let name = format!("{number}.bin");
            std::fs::write(work.join(&name), track_file(&name)).unwrap();
        }
        std::fs::write(work.join("a.cue"), SHEET).unwrap();
        for (output, codec) in [
            ("lzma.chd", "cdlz"),
            ("deflate.chd", "cdzl"),
            ("flac.chd", "cdfl"),
            ("zstd.chd", "cdzs"),
            ("none.chd", "none"),
        ] {
            make("createcd", "a.cue", output, &["-c", codec]);
        }
        std::fs::write(work.join("disk.img"), vec![0; 512 * 63 * 16 * 4]).unwrap();
        make("createhd", "disk.img", "hard_disk.chd", &[]);

        // Discs that show which system they are for
        let single = "FILE \"disc.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n";
        std::fs::write(work.join("disc.cue"), single).unwrap();
        let volume = |system: &[u8]| {
            let mut iso = vec![0; 2048 * 20];
            iso[16 * 2048..][..6].copy_from_slice(b"\x01CD001");
            iso[16 * 2048 + 8..][..system.len()].copy_from_slice(system);
            iso
        };
        let saturn = target.join("../saturn/test.iso");
        for (output, data) in [
            ("saturn.chd", std::fs::read(saturn).unwrap()),
            ("ps1.chd", volume(b"PLAYSTATION")),
            ("pc.chd", volume(b"")),
        ] {
            std::fs::write(work.join("disc.bin"), data).unwrap();
            make("createcd", "disc.cue", output, &[]);
        }
        let mut data = vec![0; 2048 * 20];
        data[0x820..0x837].copy_from_slice(b"PC Engine CD-ROM SYSTEM");
        std::fs::write(work.join("disc.bin"), data).unwrap();
        let sheet = "FILE \"4.bin\" BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
            FILE \"disc.bin\" BINARY\nTRACK 02 MODE1/2048\nINDEX 01 00:00:00\n";
        std::fs::write(work.join("disc.cue"), sheet).unwrap();
        make("createcd", "disc.cue", "pcengine.chd", &[]);
        std::fs::remove_dir_all(work).unwrap();
    }
}

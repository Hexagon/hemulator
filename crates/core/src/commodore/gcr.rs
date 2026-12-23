//! Group coded recording as Commodore's disk drives write it
//!
//! Four bits become five on the disk, so that there are never more than two
//! zeros or eight ones in a row. Ten or more ones are a SYNC mark, which
//! precedes the header and the data block of every sector.
//!
//! Reference: Immers/Neufeld, "Inside Commodore DOS" (1984)

use super::disk::{SectorError, SECTOR_SIZE};

/// Code of every nibble
const ENCODE: [u8; 16] = [
    0x0A, 0x0B, 0x12, 0x13, 0x0E, 0x0F, 0x16, 0x17, 0x09, 0x19, 0x1A, 0x1B, 0x0D, 0x1D, 0x1E, 0x15,
];

const HEADER_MARK: u8 = 0x08;
const DATA_MARK: u8 = 0x07;
const SYNC_BYTES: usize = 5;
const HEADER_GAP: usize = 9;
const GAP: u8 = 0x55;
/// Ones in a row that make a SYNC mark
const SYNC_BITS: usize = 10;

/// Sectors on a track, which is counted from 1
pub fn sectors(track: usize) -> usize {
    match track {
        0..=17 => 21,
        18..=24 => 19,
        25..=30 => 18,
        _ => 17,
    }
}

/// Speed zone of a track: 3 is the fastest, used on the outer tracks
pub fn speed_zone(track: usize) -> u8 {
    match track {
        0..=17 => 3,
        18..=24 => 2,
        25..=30 => 1,
        _ => 0,
    }
}

/// Bytes that fit on a track at 300 revolutions per minute
pub fn track_size(zone: u8) -> usize {
    [6250, 6666, 7142, 7692][zone as usize & 3]
}

/// Bytes between two sectors
fn sector_gap(zone: u8) -> usize {
    [9, 12, 17, 8][zone as usize & 3]
}

/// Encode a multiple of four bytes.
fn encode(data: &[u8], out: &mut Vec<u8>) {
    for group in data.chunks(4) {
        let bits = group.iter().fold(0u64, |bits, &byte| {
            bits << 10
                | (ENCODE[byte as usize >> 4] as u64) << 5
                | ENCODE[byte as usize & 0x0F] as u64
        });
        out.extend_from_slice(&bits.to_be_bytes()[3..]);
    }
}

/// Bytes of a recording, starting at any bit
struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl Reader<'_> {
    fn bits(&self) -> usize {
        self.data.len() * 8
    }

    fn next_bit(&mut self) -> u8 {
        let bit = self.data[self.position / 8] >> (7 - self.position % 8) & 1;
        self.position = (self.position + 1) % self.bits();
        bit
    }

    /// Move to the first bit after the next SYNC mark. Returns the bits
    /// passed, or `None` after a whole turn without one.
    fn find_sync(&mut self) -> Option<usize> {
        let mut ones = 0;
        for passed in 0..self.bits() + 8 * SYNC_BYTES {
            let start = self.position;
            if self.next_bit() != 0 {
                ones += 1;
            } else if ones >= SYNC_BITS {
                self.position = start;
                return Some(passed);
            } else {
                ones = 0;
            }
        }
        None
    }

    /// Decode bytes. Invalid codes read as zero.
    fn decode(&mut self, count: usize) -> Vec<u8> {
        let mut nibble = || {
            let code = (0..5).fold(0, |code, _| code << 1 | self.next_bit());
            ENCODE.iter().position(|&c| c == code).unwrap_or(0) as u8
        };
        (0..count).map(|_| nibble() << 4 | nibble()).collect()
    }
}

/// Record a track as the drive's DOS would format and write it.
pub fn write_track<'a>(
    track: usize,
    id: [u8; 2],
    contents: impl Fn(usize) -> (&'a [u8], SectorError),
) -> Vec<u8> {
    let zone = speed_zone(track);
    let mut out = Vec::with_capacity(track_size(zone));
    for sector in 0..sectors(track) {
        let (data, error) = contents(sector);
        let mut id = id;
        if error == SectorError::WrongId {
            id = id.map(|c| c ^ 0xFF);
        }
        let mut header_sum = track as u8 ^ sector as u8 ^ id[0] ^ id[1];
        if error == SectorError::HeaderChecksum {
            header_sum ^= 0xFF;
        }
        let header_mark = if error == SectorError::NoHeader {
            0xFF
        } else {
            HEADER_MARK
        };
        let data_mark = if error == SectorError::NoData {
            0x00
        } else {
            DATA_MARK
        };
        let sync = if error == SectorError::NoSync {
            GAP
        } else {
            0xFF
        };

        out.extend([sync; SYNC_BYTES]);
        encode(
            &[
                header_mark,
                header_sum,
                sector as u8,
                track as u8,
                id[1],
                id[0],
                0x0F,
                0x0F,
            ],
            &mut out,
        );
        out.extend([GAP; HEADER_GAP]);
        out.extend([sync; SYNC_BYTES]);
        let mut sum = data.iter().fold(0, |sum, byte| sum ^ byte);
        if error == SectorError::DataChecksum {
            sum ^= 0xFF;
        }
        let mut block = Vec::with_capacity(SECTOR_SIZE + 4);
        block.push(data_mark);
        block.extend_from_slice(data);
        block.extend([sum, 0, 0]);
        encode(&block, &mut out);
        out.extend(std::iter::repeat_n(GAP, sector_gap(zone)));
    }
    out.resize(track_size(zone), GAP);
    out
}

/// Read the sectors of a track: number, contents and state of each one found.
pub fn read_track(recording: &[u8]) -> Vec<(usize, Vec<u8>, SectorError)> {
    let mut found: Vec<(usize, Vec<u8>, SectorError)> = Vec::new();
    if recording.is_empty() {
        return found;
    }
    let mut reader = Reader {
        data: recording,
        position: 0,
    };
    let mut passed = 0;
    while let Some(skipped) = reader.find_sync() {
        passed += skipped;
        if passed > reader.bits() + 8 * SYNC_BYTES {
            break;
        }
        let start = reader.position;
        let header = reader.decode(6);
        reader.position = start;
        if header[0] != HEADER_MARK {
            continue;
        }
        let sector = header[2] as usize;
        if found.iter().any(|(number, ..)| *number == sector) {
            continue;
        }
        let Some(skipped) = reader.find_sync() else {
            break;
        };
        passed += skipped;
        let start = reader.position;
        let mut block = reader.decode(SECTOR_SIZE + 2);
        reader.position = start;
        let sum = block[1..].iter().fold(0, |sum, byte| sum ^ byte);
        let error = if header[1..].iter().fold(0, |sum, byte| sum ^ byte) != 0 {
            SectorError::HeaderChecksum
        } else if block[0] != DATA_MARK {
            SectorError::NoData
        } else if sum != 0 {
            SectorError::DataChecksum
        } else {
            SectorError::None
        };
        block.truncate(SECTOR_SIZE + 1);
        found.push((sector, block.split_off(1), error));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_survive_recording() {
        for track in [1, 18, 25, 35] {
            let data: Vec<Vec<u8>> = (0..sectors(track))
                .map(|sector| (0..256).map(|i| (i * 7 + sector * 13) as u8).collect())
                .collect();
            let mut recording = write_track(track, *b"AB", |s| (&data[s], SectorError::None));
            assert_eq!(recording.len(), track_size(speed_zone(track)));
            // The start of the track is anywhere
            recording.rotate_left(1234);
            let mut sectors = read_track(&recording);
            sectors.sort_by_key(|s| s.0);
            assert_eq!(sectors.len(), data.len());
            for (i, (number, contents, error)) in sectors.into_iter().enumerate() {
                assert_eq!((number, error), (i, SectorError::None));
                assert_eq!(contents, data[i]);
            }
        }
    }

    #[test]
    fn errors_are_recorded() {
        let data = [0x12; 256];
        let recording = write_track(18, *b"AB", |s| {
            let error = match s {
                3 => SectorError::DataChecksum,
                4 => SectorError::NoHeader,
                _ => SectorError::None,
            };
            (&data, error)
        });
        let sectors = read_track(&recording);
        assert_eq!(sectors.len(), 18);
        for (number, _, error) in sectors {
            let expected = if number == 3 {
                SectorError::DataChecksum
            } else {
                SectorError::None
            };
            assert_eq!(error, expected);
        }
    }

    #[test]
    fn noise_does_not_hang() {
        assert!(read_track(&[]).is_empty());
        assert!(read_track(&[0xFF; 100]).is_empty());
        assert!(read_track(&[0x55; 100]).is_empty());
        let noise: Vec<u8> = (0..7000u32).map(|i| ((i * i) >> 5) as u8).collect();
        read_track(&noise);
    }
}

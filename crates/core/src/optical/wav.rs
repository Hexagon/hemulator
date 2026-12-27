//! WAV files as the tracks of a CUE sheet
//!
//! Only the format of a CD: 16 bits, stereo, 44.1 kHz.
//!
//! TODO: Convert other formats. They are read as if they were raw samples.

use super::disc::SectorSource;

/// Most chunks to look at before the samples
const MAX_CHUNKS: usize = 64;

/// A part of another source
struct Part {
    source: Box<dyn SectorSource>,
    start: u64,
    len: u64,
}

impl SectorSource for Part {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        buf.fill(0);
        let count = self.len.saturating_sub(offset).min(buf.len() as u64) as usize;
        self.source.read_at(self.start + offset, &mut buf[..count])
    }
}

/// The samples of a WAV file. A file that is not one is returned as it is, since some
/// CUE sheets have the wrong type.
pub(super) fn samples(source: Box<dyn SectorSource>) -> std::io::Result<Box<dyn SectorSource>> {
    Ok(match find_samples(&*source)? {
        Some((start, len)) => Box::new(Part { source, start, len }),
        None => source,
    })
}

/// Position and length of the samples
fn find_samples(source: &dyn SectorSource) -> std::io::Result<Option<(u64, u64)>> {
    let mut head = [0; 12];
    source.read_at(0, &mut head)?;
    if head[..4] != *b"RIFF" || head[8..] != *b"WAVE" {
        return Ok(None);
    }
    let mut at = 12;
    for _ in 0..MAX_CHUNKS {
        let mut chunk = [0; 8];
        source.read_at(at, &mut chunk)?;
        let [.., a, b, c, d] = chunk;
        let size = u64::from(u32::from_le_bytes([a, b, c, d]));
        at += 8;
        match &chunk[..4] {
            b"fmt " => {
                let mut format = [0; 16];
                source.read_at(at, &mut format)?;
                let hz = u32::from_le_bytes([format[4], format[5], format[6], format[7]]);
                if (format[2], hz, format[14]) != (2, 44_100, 16) {
                    return Ok(None);
                }
            }
            b"data" => {
                return Ok(Some((at, size.min(source.len().saturating_sub(at)))));
            }
            _ => {}
        }
        at += size.next_multiple_of(2);
        if at >= source.len() {
            break;
        }
    }
    Ok(None)
}

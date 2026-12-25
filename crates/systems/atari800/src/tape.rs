//! Cassette tapes in the `.cas` format
//!
//! The recorder makes two tones for the levels of the serial line, so a tape is
//! kept as the times between two changes of the level. A `.cas` file has chunks
//! with four letters, a length and a value of 16 bits:
//!
//! | Chunk  | Contents |
//! |--------|----------|
//! | `FUJI` | Name; the first chunk |
//! | `baud` | The value is the speed of the following data |
//! | `data` | The value is a pause in ms; then bytes, each with a start and a stop bit |
//! | `fsk ` | The value is a pause in ms; then times in 0.1 ms, the first at the low level |
//!
//! Reference: <http://a8cas.sourceforge.net/format-cas.html>

use thiserror::Error;

const DEFAULT_BAUD: u32 = 600;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TapeError {
    #[error("not a tape for the Atari")]
    NotATape,
    #[error("the tape has no data")]
    Empty,
}

/// Whether a file starts like a `.cas` file for the Atari
pub fn is_tape(file: &[u8]) -> bool {
    file.starts_with(b"FUJI")
}

/// Times between level changes in microseconds; the first is at the high level.
pub fn parse(file: &[u8]) -> Result<Vec<u32>, TapeError> {
    if !is_tape(file) {
        return Err(TapeError::NotATape);
    }
    let mut signal = Signal::default();
    let mut baud = DEFAULT_BAUD;
    let mut rest = file;
    while let Some((header, after)) = rest.split_first_chunk::<8>() {
        let len = u16::from_le_bytes([header[4], header[5]]) as usize;
        let value = u16::from_le_bytes([header[6], header[7]]) as u32;
        let (data, next) = after.split_at(len.min(after.len()));
        match &header[..4] {
            b"baud" => baud = value.max(1),
            b"data" => {
                signal.add(true, value as f64 * 1000.0);
                let bit = 1e6 / baud as f64;
                for &byte in data {
                    signal.add(false, bit);
                    for i in 0..8 {
                        signal.add(byte >> i & 1 != 0, bit);
                    }
                    signal.add(true, bit);
                }
            }
            b"fsk " => {
                signal.add(true, value as f64 * 1000.0);
                for (i, time) in data.as_chunks::<2>().0.iter().enumerate() {
                    let time = u16::from_le_bytes([time[0], time[1]]);
                    signal.add(i % 2 == 1, time as f64 * 100.0);
                }
            }
            // TODO: Chunks of turbo tapes: pwms, pwmc, pwmd and pwml (see TODO.md)
            _ => {}
        }
        rest = next;
    }
    // The last bits need a signal after them
    signal.add(true, 100_000.0);
    if signal.times.len() < 3 {
        return Err(TapeError::Empty);
    }
    Ok(signal.finish())
}

#[derive(Default)]
struct Signal {
    /// Alternately at the high and the low level
    times: Vec<f64>,
}

impl Signal {
    fn add(&mut self, level: bool, time: f64) {
        let high_is_last = self.times.len() % 2 == 1;
        if level == high_is_last {
            if let Some(last) = self.times.last_mut() {
                *last += time;
                return;
            }
        }
        if self.times.is_empty() && !level {
            self.times.push(0.0);
        }
        self.times.push(time);
    }

    /// Round without letting the errors add up.
    fn finish(self) -> Vec<u32> {
        let mut exact = 0.0;
        let mut rounded = 0u64;
        self.times
            .into_iter()
            .map(|time| {
                exact += time;
                let step = (exact as u64) - rounded;
                rounded += step;
                step as u32
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(name: &[u8; 4], value: u16, data: &[u8]) -> Vec<u8> {
        let mut chunk = name.to_vec();
        chunk.extend((data.len() as u16).to_le_bytes());
        chunk.extend(value.to_le_bytes());
        chunk.extend(data);
        chunk
    }

    #[test]
    fn bytes_become_bits() {
        let file = [
            chunk(b"FUJI", 0, b"x"),
            chunk(b"baud", 1000, &[]),
            chunk(b"data", 50, &[0x0F]),
            chunk(b"fsk ", 1, &[5, 0, 7, 0]),
        ]
        .concat();
        // Pause; start bit; four 1 bits; four 0 bits; stop bit and pause; ...
        let expected = [50_000, 1000, 4000, 4000, 2000, 500, 100_700];
        assert_eq!(parse(&file).unwrap(), expected);
    }

    #[test]
    fn other_files_are_refused() {
        assert_eq!(parse(b"\x1F\xA6\xDE\xBA"), Err(TapeError::NotATape));
        assert_eq!(parse(&chunk(b"FUJI", 0, b"")), Err(TapeError::Empty));
        // Cut off in a chunk
        let file = [chunk(b"FUJI", 0, b""), chunk(b"data", 9, &[0; 9])].concat();
        assert!(parse(&file[..file.len() - 5]).is_ok());
        assert!(parse(&file[..12]).is_err());
    }
}

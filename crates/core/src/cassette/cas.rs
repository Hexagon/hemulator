//! `.cas` files of the MSX: the bytes on the tape, in blocks that each start with
//! a signature at a multiple of 8 bytes
//!
//! On the tape a block is a pause, a long tone of 1 bits, and its bytes: a start
//! bit (0), eight data bits from the lowest, and two stop bits (1). A 0 is one wave
//! of the low frequency, a 1 two waves of twice that frequency.
//!
//! Reference: *MSX Technical Data Book*, "Cassette interface"

/// Start of each block
pub const SIGNATURE: [u8; 8] = [0x1F, 0xA6, 0xDE, 0xBA, 0xCC, 0x13, 0x7D, 0x74];

/// The faster of the two standard speeds. The computer measures it.
const BAUD: u64 = 2400;
/// Bits in the tone before a file, and before the other blocks of it
const LONG_TONE: usize = 16_000;
const SHORT_TONE: usize = 4_000;
const LONG_PAUSE_US: u32 = 2_000_000;
const SHORT_PAUSE_US: u32 = 1_000_000;

/// Least number of level changes in a tone before data
const MIN_TONE: usize = 400;
/// Longest half wave of a 0 bit
const MAX_HALF_WAVE_US: u32 = 1_500;

/// Blocks that start a file repeat its type ten times
const ASCII: u8 = 0xEA;
const FILE_TYPES: [u8; 3] = [ASCII, 0xD0, 0xD3];
const TYPE_LENGTH: usize = 10;
const END_OF_FILE: u8 = 0x1A;

/// Kind of the first file on a tape
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    /// BASIC program as text, or other text (`SAVE "CAS:"`)
    Ascii,
    /// Machine code (`BSAVE`)
    Binary,
    /// BASIC program (`CSAVE`)
    Basic,
}

fn type_of(block: &[u8]) -> Option<u8> {
    let first = *block.first()?;
    let repeated = block.get(..TYPE_LENGTH)?.iter().all(|&byte| byte == first);
    (repeated && FILE_TYPES.contains(&first)).then_some(first)
}

/// Contents of the blocks. A blank tape can have an empty one.
fn blocks(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at + SIGNATURE.len() <= data.len() {
        if data[at..].starts_with(&SIGNATURE) {
            starts.push(at);
            at += SIGNATURE.len();
        } else {
            at += 1;
        }
    }
    let ends = starts.iter().skip(1).copied().chain([data.len()]);
    let ranges = starts.iter().zip(ends);
    let blocks = ranges.map(|(&start, end)| &data[start + SIGNATURE.len()..end]);
    blocks.filter(|block| !block.is_empty()).collect()
}

/// Kind of the first file, if it is one that BASIC can load
pub fn first_file(data: &[u8]) -> Option<FileType> {
    match type_of(blocks(data).first()?)? {
        ASCII => Some(FileType::Ascii),
        0xD0 => Some(FileType::Binary),
        _ => Some(FileType::Basic),
    }
}

struct Writer {
    pulses: Vec<u32>,
    /// Bits since the last pause, to round their total time and not each one
    bits: u64,
}

impl Writer {
    fn bit(&mut self, bit: bool) {
        let parts = if bit { 4 } else { 2 };
        let time_us = |part: u64| (self.bits * parts + part) * 1_000_000 / (parts * BAUD);
        self.pulses
            .extend((0..parts).map(|part| (time_us(part + 1) - time_us(part)) as u32));
        self.bits += 1;
    }

    fn block(&mut self, pause_us: u32, tone: usize, bytes: &[u8]) {
        // The last pulse is always a low one
        if let Some(last) = self.pulses.last_mut() {
            *last += pause_us;
        }
        self.bits = 0;
        for _ in 0..tone {
            self.bit(true);
        }
        for byte in bytes {
            self.bit(false);
            for bit in 0..8 {
                self.bit(byte >> bit & 1 != 0);
            }
            self.bit(true);
            self.bit(true);
        }
    }
}

/// The signal on the tape: times between level changes, starting with the low level
pub fn pulses(data: &[u8]) -> Vec<u32> {
    let mut writer = Writer {
        pulses: vec![0],
        bits: 0,
    };
    // Blocks that follow in the same file
    let mut following = 0;
    for block in blocks(data) {
        let starts_file = following == 0;
        if starts_file {
            following = match type_of(block) {
                Some(ASCII) => usize::MAX,
                Some(_) => 1,
                None => 0,
            };
            writer.block(LONG_PAUSE_US, LONG_TONE, block);
        } else {
            writer.block(SHORT_PAUSE_US, SHORT_TONE, block);
            following -= 1;
            // Text has as many blocks as it takes to its end mark
            if following > 1 && block.contains(&END_OF_FILE) {
                following = 0;
            }
        }
    }
    writer.block(LONG_PAUSE_US, 0, &[]);
    writer.pulses
}

/// Find the blocks in a recorded signal of any speed. Returns a `.cas` file.
pub fn from_pulses(pulses: &[u32]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut at = 0;
    while let Some((start, half_wave)) = find_tone(pulses, at) {
        at = start;
        let block = read_block(pulses, &mut at, half_wave);
        if !block.is_empty() {
            data.resize(data.len().next_multiple_of(SIGNATURE.len()), 0);
            data.extend(SIGNATURE);
            data.extend(block);
        }
    }
    data
}

/// Look for a tone. Returns where it ends and the length of its half waves.
fn find_tone(pulses: &[u32], from: usize) -> Option<(usize, u32)> {
    let mut start = from;
    let mut sum = 0u64;
    for (at, &pulse) in pulses.iter().enumerate().skip(from) {
        let count = (at - start) as u64;
        let average = sum.checked_div(count).unwrap_or(pulse as u64);
        let is_same = (average / 2..=average * 3 / 2).contains(&(pulse as u64));
        if !is_same || pulse == 0 {
            // The tone ends with the first start bit, which has long half waves
            if count >= MIN_TONE as u64 && pulse as u64 > average {
                return Some((at, average as u32));
            }
            (start, sum) = (at, 0);
        }
        sum += pulse as u64;
    }
    None
}

/// Read bytes until the signal ends or is no longer one of bytes
fn read_block(pulses: &[u32], at: &mut usize, half_wave: u32) -> Vec<u8> {
    let limit = (half_wave * 4).min(MAX_HALF_WAVE_US);
    let is_long = |at: usize| match pulses.get(at) {
        Some(&pulse) if pulse > limit => None,
        Some(&pulse) => Some(pulse > half_wave * 3 / 2),
        None => None,
    };
    let read_bit = |at: &mut usize| {
        let long = is_long(*at)?;
        *at += if long { 2 } else { 4 };
        Some(!long)
    };
    let mut block = Vec::new();
    loop {
        // The stop bits, and any pause of the program in which it writes 1 bits
        while is_long(*at) == Some(false) {
            *at += 1;
        }
        if read_bit(at).is_none() {
            return block;
        }
        let bits: Option<Vec<bool>> = (0..8).map(|_| read_bit(at)).collect();
        let Some(bits) = bits else {
            return block;
        };
        let byte = (0..8).fold(0, |byte, bit| byte | (bits[bit] as u8) << bit);
        block.push(byte);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(blocks: &[&[u8]]) -> Vec<u8> {
        let mut data = Vec::new();
        for block in blocks {
            data.resize(data.len().next_multiple_of(8), 0);
            data.extend(SIGNATURE);
            data.extend(*block);
        }
        data
    }

    fn tones(data: &[u8]) -> Vec<bool> {
        let pulses = pulses(data);
        let pauses = pulses.iter().filter(|&&p| p > 900_000);
        pauses.map(|&p| p > 1_900_000).collect()
    }

    #[test]
    fn signal_of_a_byte() {
        let signal = pulses(&file(&[&[0x02]]));
        // The pause, the tone, and 11 bits, of which 8 are 0
        assert_eq!(signal.len(), 1 + 4 * LONG_TONE + 8 * 2 + 3 * 4);
        assert_eq!(signal[..5], [2_000_000, 104, 104, 104, 104]);
        assert_eq!(signal[1..].iter().filter(|p| **p > 200).count(), 16 + 1);
        let time: u64 = signal[1..].iter().map(|&p| p as u64).sum();
        let bits = (LONG_TONE + 11) as u64;
        assert_eq!(time - 2_000_000, bits * 1_000_000 / BAUD);
    }

    #[test]
    fn files_have_long_tones() {
        let (basic, text) = ([0xD3; 16], [0xEA; 16]);
        let (part, end) = ([1; 256], [END_OF_FILE; 256]);
        let data = file(&[&basic, &part, &text, &part, &part, &end, &part, &basic]);
        let long = [true, false, true, false, false, false, true, true];
        assert_eq!(tones(&data)[..8], long);
        assert_eq!(first_file(&data), Some(FileType::Basic));
        assert_eq!(first_file(&file(&[&text])), Some(FileType::Ascii));
        assert_eq!(first_file(&file(&[&part[..4]])), None);
        assert_eq!(first_file(&[]), None);
    }

    #[test]
    fn a_recorded_signal_gives_the_file_back() {
        let all: Vec<u8> = (0..=255).collect();
        let data = file(&[&[0xD0; 16], &all, &[0x00; 9], &[0xFF; 9]]);
        assert_eq!(from_pulses(&pulses(&data)), data);
        // Half the speed, waves that are not symmetric, and a last wave without end
        let mut signal = pulses(&data);
        for (at, pulse) in signal.iter_mut().enumerate() {
            *pulse = *pulse * 2 + [30, 0][at % 2];
        }
        signal.pop();
        assert_eq!(from_pulses(&signal), data);
        assert!(from_pulses(&[0, 5, 100, 0, 0]).is_empty());
        assert!(from_pulses(&[417; 5000]).is_empty());
    }
}

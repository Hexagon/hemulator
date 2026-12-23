//! T64: a collection of programs in one file, as the C64S emulator used them
//!
//! It is not a tape recording: the programs are stored ready to be put into
//! memory.
//!
//! Reference: "T64" by Peter Schepers

/// A program in the collection
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Name in PETSCII, without the padding
    pub name: Vec<u8>,
    /// Load address and contents, as in a PRG file
    pub program: Vec<u8>,
}

/// List the programs; `None` if this is not a T64 file.
pub fn read(data: &[u8]) -> Option<Vec<Entry>> {
    if !data.starts_with(b"C64") || data.len() < 64 || data.starts_with(b"C64-TAPE-RAW") {
        return None;
    }
    let u16_at = |p: usize| u16::from_le_bytes([data[p], data[p + 1]]);
    let count = u16_at(34).max(1) as usize;
    let mut entries = Vec::new();
    for index in 0..count {
        let place = 64 + index * 32;
        let Some(record) = data.get(place..place + 32) else {
            break;
        };
        if record[0] == 0 {
            continue;
        }
        let (start, end) = (u16_at(place + 2), u16_at(place + 4));
        let offset = u32::from_le_bytes(record[8..12].try_into().unwrap()) as usize;
        let Some(contents) = data.get(offset..) else {
            continue;
        };
        // Many files have a wrong end address
        let next = (0..count)
            .filter_map(|i| data.get(64 + i * 32 + 8..64 + i * 32 + 12))
            .map(|o| u32::from_le_bytes(o.try_into().unwrap()) as usize)
            .filter(|&o| o > offset)
            .min()
            .unwrap_or(data.len());
        let available = contents.len().min(next - offset);
        let length = match end.wrapping_sub(start) as usize {
            0 => available,
            _ if end == 0xC3C6 => available,
            length => length.min(available),
        };
        let name = &record[16..32];
        let used = name.iter().rposition(|&c| c != b' ' && c != 0xA0);
        let mut program = start.to_le_bytes().to_vec();
        program.extend_from_slice(&contents[..length]);
        entries.push(Entry {
            name: name[..used.map_or(0, |p| p + 1)].to_vec(),
            program,
        });
    }
    Some(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_listed() {
        let mut data = b"C64 tape image file".to_vec();
        data.resize(64 + 64, 0);
        data[34] = 2;
        let mut record = |i: usize, start: u16, end: u16, offset: u32, name: &[u8; 16]| {
            let r = &mut data[64 + i * 32..][..32];
            r[0] = 1;
            r[1] = 0x82;
            r[2..4].copy_from_slice(&start.to_le_bytes());
            r[4..6].copy_from_slice(&end.to_le_bytes());
            r[8..12].copy_from_slice(&offset.to_le_bytes());
            r[16..].copy_from_slice(name);
        };
        record(0, 0x0801, 0x0804, 128, b"FIRST           ");
        record(1, 0xC000, 0xC3C6, 131, b"SECOND ONE      ");
        data.extend([1, 2, 3, 4, 5]);
        let entries = read(&data).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, b"FIRST");
        assert_eq!(entries[0].program, [1, 8, 1, 2, 3]);
        assert_eq!(entries[1].name, b"SECOND ONE");
        assert_eq!(entries[1].program, [0, 0xC0, 4, 5]);
        assert!(read(b"C64").is_none());
        assert!(read(&[0; 200]).is_none());
        for length in 0..data.len() {
            let _ = read(&data[..length]);
        }
    }
}

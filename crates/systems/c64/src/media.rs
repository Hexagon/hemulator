//! Which file goes where
//!
//! Mount points are named by their ids: "Program", "Disk", "Tape" and
//! "Cartridge", and the ROMs "KERNAL", "BASIC", "Characters" and "Drive".

/// Mount point for a ROM image, recognized by its contents, so that the name
/// of the file does not matter. Versions other than Commodore's work as well
/// if they keep the usual entry points.
pub fn identify_rom(data: &[u8]) -> Option<&'static str> {
    let vector = |end: usize| {
        let at = data.len().checked_sub(end)?;
        Some(u16::from_le_bytes([data[at], data[at + 1]]))
    };
    match data.len() {
        // The "@" and "A" of the character set
        0x1000 if data.starts_with(&[0x3C, 0x66, 0x6E, 0x6E, 0x60, 0x62, 0x3C]) => {
            Some("Characters")
        }
        0x2000 if data[4..].starts_with(b"CBMBASIC") => Some("BASIC"),
        // The start vector
        0x2000 if vector(4) == Some(0xFCE2) => Some("KERNAL"),
        // BASIC and KERNAL in one chip
        0x4000 if data[4..].starts_with(b"CBMBASIC") => Some("KERNAL"),
        0x4000 if vector(4) == Some(0xEAA0) => Some("Drive"),
        _ => None,
    }
}

/// Mount point for a program, disk, tape or cartridge, by the extension of
/// its file or its contents
pub fn mount_point(data: &[u8], extension: &str) -> Option<&'static str> {
    if let Some(rom) = identify_rom(data) {
        return Some(rom);
    }
    match extension.to_ascii_lowercase().as_str() {
        "prg" | "p00" | "t64" => Some("Program"),
        "d64" | "g64" => Some("Disk"),
        "tap" | "wav" => Some("Tape"),
        "crt" | "bin" => Some("Cartridge"),
        _ if data.starts_with(b"C64 CARTRIDGE") => Some("Cartridge"),
        _ if data.starts_with(b"C64-TAPE-RAW") => Some("Tape"),
        _ if data.starts_with(b"GCR-1541") => Some("Disk"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roms_are_recognized() {
        let mut kernal = vec![0; 0x2000];
        assert_eq!(identify_rom(&kernal), None);
        kernal[0x1FFC..0x1FFE].copy_from_slice(&[0xE2, 0xFC]);
        assert_eq!(identify_rom(&kernal), Some("KERNAL"));
        let mut both = vec![0; 0x2000];
        both[4..12].copy_from_slice(b"CBMBASIC");
        assert_eq!(identify_rom(&both), Some("BASIC"));
        both.extend(&kernal);
        assert_eq!(identify_rom(&both), Some("KERNAL"));
        assert_eq!(identify_rom(&[]), None);
    }

    #[test]
    fn files_go_to_their_place() {
        assert_eq!(mount_point(&[1, 8], "PRG"), Some("Program"));
        assert_eq!(mount_point(b"GCR-1541", ""), Some("Disk"));
        assert_eq!(mount_point(&[], "txt"), None);
    }
}

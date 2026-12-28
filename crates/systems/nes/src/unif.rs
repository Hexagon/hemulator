//! UNIF images, a format that says the name of the board in place of a number. They are
//! turned into a NES 2.0 image, so that everything after this knows only one format.

use std::io::{Error, ErrorKind};

pub const MAGIC: &[u8] = b"UNIF";

/// The names after a prefix such as `NES-` or `UNL-`, and the mapper of the board
#[rustfmt::skip]
const BOARDS: &[(u16, &[&str])] = &[
    (0, &["NROM", "NROM-128", "NROM-256", "RROM", "RROM-128", "FAMILYBASIC", "HROM", "RTROM", "SROM", "STROM"]),
    (1, &[
        "SAROM", "SBROM", "SCROM", "SC1ROM", "SEROM", "SFROM", "SF1ROM", "SFEXPROM", "SGROM", "SHROM",
        "SH1ROM", "SIROM", "SJROM", "SKROM", "SKEPROM", "SLROM", "SL1ROM", "SL2ROM", "SL3ROM", "SLRROM",
        "SMROM", "SNROM", "SNWEPROM", "SOROM", "SUROM", "SXROM",
    ]),
    (2, &["UNROM", "UOROM"]),
    (3, &["CNROM"]),
    (4, &[
        "HKROM", "TBROM", "TEROM", "TFROM", "TGROM", "TKROM", "TLROM", "TL1ROM", "TL2ROM", "TNROM",
        "TR1ROM", "TSROM", "TVROM", "B4",
    ]),
    (5, &["EKROM", "ELROM", "ETROM", "EWROM"]),
    (7, &["AMROM", "ANROM", "AN1ROM", "AOROM"]),
    (9, &["PNROM", "PEEOROM"]),
    (10, &["FJROM", "FKROM"]),
    (13, &["CPROM"]),
    (19, &["CHINA_ER_SAN2"]),
    (29, &["RET-CUFROM"]),
    (30, &["UNROM-512-8", "UNROM-512-16", "UNROM-512-32"]),
    (34, &["BNROM"]),
    (45, &["SUPERHIK8IN1"]),
    (53, &["SUPERVISION16IN1"]),
    (58, &["GK-192"]),
    (59, &["D1038"]),
    (66, &["GNROM", "MHROM"]),
    (68, &["NTBROM"]),
    (69, &["BTR", "JLROM", "JSROM"]),
    (71, &["BF9093"]),
    (85, &["VRC7"]),
    (90, &["TEK90"]),
    (93, &["SUNSOFT_UNROM"]),
    (118, &["TKSROM", "TLSROM"]),
    (119, &["TQROM"]),
    (133, &["SA-72008"]),
    (146, &["SA-016-1M"]),
    (148, &["SA-0037"]),
    (149, &["SA-0036"]),
    (150, &["SACHEN-74LS374N"]),
    (201, &["NOVELDIAMOND9999999IN1"]),
    (206, &["DEROM", "DE1ROM", "DRROM"]),
    (226, &["42IN1RESETSWITCH"]),
    (227, &["43272", "WAIXING-FW01"]),
    (243, &["SACHEN-74LS374NA"]),
];

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}

fn mapper(board: &str) -> Option<u16> {
    let mut board = board.to_uppercase();
    board.retain(|c| !c.is_whitespace());
    let prefixes = ["NES-", "UNL-", "HVC-", "BTL-", "BMC-"];
    let name = prefixes
        .iter()
        .find_map(|prefix| board.strip_prefix(prefix));
    let name = name.unwrap_or(&board);
    let row = BOARDS.iter().find(|(_, names)| names.contains(&name));
    row.map(|row| row.0)
}

/// The two halves of a size in a NES 2.0 header
fn size_bytes(rom: &[u8], unit: usize) -> [u8; 2] {
    [(rom.len() / unit) as u8, ((rom.len() / unit) >> 8) as u8]
}

/// The error is of the kind `Unsupported` if only the board is missing.
pub fn to_nes2(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut chunks = data.get(32..).ok_or_else(|| invalid("no header"))?;
    let (mut prg, mut chr) = (vec![Vec::new(); 16], vec![Vec::new(); 16]);
    let (mut board, mut battery, mut four_screens, mut vertical) = (None, 0, 0, 0);
    let (mut timing, mut controllers) = (0, 0);
    while let Some((header, rest)) = chunks.split_at_checked(8) {
        let size = header[4..].iter().rev();
        let size = size.fold(0, |size, &byte| size << 8 | byte as usize);
        let Some((contents, rest)) = rest.split_at_checked(size) else {
            return Err(invalid("a part is cut off"));
        };
        chunks = rest;
        let first = contents.first().copied().unwrap_or(0);
        let number = (header[3] as char).to_digit(16);
        match (&header[..4], number) {
            (b"MAPR", _) => {
                let name = contents.split(|&byte| byte == 0).next();
                board = name.map(|name| String::from_utf8_lossy(name).into_owned());
            }
            (b"MIRR", _) => (vertical, four_screens) = ((first == 1) as u8, (first == 4) as u8),
            (b"BATR", _) => battery = 1,
            (b"TVCI", _) => timing = first.min(2),
            // One bit for each kind that works
            (b"CTRL", _) => {
                controllers = match first {
                    _ if first & 0x02 != 0 => 0x08,
                    _ if first & 0x08 != 0 => 0x0F,
                    _ if first & 0x20 != 0 => 0x02,
                    _ => 0x01,
                }
            }
            ([b'P', b'R', b'G', _], Some(number)) => prg[number as usize] = contents.to_vec(),
            ([b'C', b'H', b'R', _], Some(number)) => chr[number as usize] = contents.to_vec(),
            _ => {}
        }
    }
    let board = board.ok_or_else(|| invalid("no board"))?;
    let mapper = mapper(&board).ok_or_else(|| Error::new(ErrorKind::Unsupported, board.clone()))?;
    let (mut prg, mut chr) = (prg.concat(), chr.concat());
    prg.resize(prg.len().next_multiple_of(0x4000), 0xFF);
    chr.resize(chr.len().next_multiple_of(0x2000), 0xFF);

    /// 64 bytes shifted by this
    const KB_8: u8 = 7;
    let ram = match mapper {
        1 if board.contains("SOROM") => KB_8 + 1,
        1 if board.contains("SXROM") => KB_8 + 2,
        _ => KB_8,
    };
    let is_mmc6 = board.contains("HKROM");
    let ([prg_low, prg_high], [chr_low, chr_high]) =
        (size_bytes(&prg, 0x4000), size_bytes(&chr, 0x2000));
    let mut image = b"NES\x1A".to_vec();
    image.extend([
        prg_low,
        chr_low,
        (mapper as u8) << 4 | four_screens << 3 | battery << 1 | vertical,
        mapper as u8 & 0xF0 | 0x08,
        (is_mmc6 as u8) << 4 | (mapper >> 8) as u8,
        chr_high << 4 | prg_high,
        ram << (4 * battery),
        if chr.is_empty() { KB_8 } else { 0 },
        timing,
        0,
        0,
        controllers,
    ]);
    image.extend(prg);
    image.extend(chr);
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::{Cartridge, Mirroring};
    use crate::input::Controllers;
    use emu_core::apu::TimingMode;

    fn image(chunks: &[(&str, &[u8])]) -> Vec<u8> {
        let mut image = MAGIC.to_vec();
        image.resize(32, 0);
        for (name, contents) in chunks {
            image.extend(name.bytes());
            image.extend((contents.len() as u32).to_le_bytes());
            image.extend(*contents);
        }
        image
    }

    #[test]
    fn the_parts_come_in_order() {
        let unif = image(&[
            ("NAME", b"A game\0"),
            ("PRG1", &[2; 0x4000]),
            ("MAPR", b"NES-TLROM\0"),
            ("CHR0", &[3; 0x2000]),
            ("PRG0", &[1; 0x4000]),
            ("MIRR", &[1]),
            ("BATR", &[1]),
            ("TVCI", &[1]),
            ("CTRL", &[2]),
        ]);
        let cart = Cartridge::from_bytes(&unif).unwrap();
        assert_eq!((cart.mapper, cart.mirroring), (4, Mirroring::Vertical));
        assert_eq!(cart.prg_rom, [[1; 0x4000], [2; 0x4000]].concat());
        assert_eq!(cart.chr_rom, [3; 0x2000]);
        assert!(cart.has_battery && cart.ram_size == 0x2000);
        assert_eq!(cart.timing, TimingMode::Pal);
        assert_eq!(cart.controllers, Some(Controllers::Zapper));
    }

    #[test]
    fn boards_that_are_not_known_are_named() {
        let unif = image(&[("MAPR", b"UNL-OneBus\0"), ("PRG0", &[0; 0x4000])]);
        let error = Cartridge::from_bytes(&unif).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(error.to_string(), "UNL-OneBus");
        assert!(to_nes2(&unif[..unif.len() - 1]).is_err());
        assert!(to_nes2(MAGIC).is_err());
    }

    #[test]
    fn every_board_in_the_list_is_supported() {
        for (mapper, names) in BOARDS {
            assert_ne!(
                crate::mappers::name(*mapper),
                "Unknown",
                "{mapper} {names:?}"
            );
            for name in *names {
                assert_eq!(super::mapper(&format!("NES-{name}")), Some(*mapper));
            }
        }
    }
}

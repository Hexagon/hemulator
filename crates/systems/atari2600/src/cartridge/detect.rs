//! Finds out which board an image was made for.
//!
//! Images have no header. The size narrows the choice down, and the code
//! gives the rest away: a program has to access the addresses that switch its
//! banks, so the instructions that refer to each scheme's addresses are
//! counted.

use super::{dpc, dpc_plus, supercharger, CdfVersion, Scheme};
use std::ops::RangeInclusive;

/// Instructions with an absolute address that are used to access hotspots:
/// loads, stores, compares, BIT, NOP and the indexed forms
const ABSOLUTE: [u8; 21] = [
    0x0C, 0x0D, 0x1D, 0x2C, 0x2D, 0x4D, 0x6D, 0x8C, 0x8D, 0x8E, 0x99, 0x9D, 0xAC, 0xAD, 0xAE, 0xB9,
    0xBD, 0xCC, 0xCD, 0xDD, 0xEC,
];
const JSR: u8 = 0x20;

struct Code<'a>(&'a [u8]);

impl Code<'_> {
    fn operands(&self) -> impl Iterator<Item = u16> + '_ {
        self.0
            .windows(3)
            .filter(|w| ABSOLUTE.contains(&w[0]))
            .map(|w| u16::from_le_bytes([w[1], w[2]]))
    }

    /// Instructions that access an address in the window ($1000-$1FFF)
    fn references(&self, range: RangeInclusive<u16>) -> usize {
        self.operands()
            .filter(|&addr| addr & 0x1000 != 0 && range.contains(&(addr & 0x1FFF)))
            .count()
    }

    /// Instructions that access one of the addresses outside of the window
    fn references_low(&self, addresses: &[u16]) -> usize {
        self.operands()
            .filter(|addr| addresses.contains(addr))
            .count()
    }

    fn contains(&self, bytes: &[u8]) -> bool {
        self.count(bytes) != 0
    }

    fn count(&self, bytes: &[u8]) -> usize {
        self.0.windows(bytes.len()).filter(|w| *w == bytes).count()
    }

    /// Different bank numbers stored with STA/STX/STY to a zero page hotspot
    fn zero_page_stores(&self, addr: u8) -> usize {
        self.count(&[0x85, addr]) + self.count(&[0x86, addr]) + self.count(&[0x84, addr])
    }

    /// Activision's FE scheme tells the banks apart by address bit 13. The
    /// first one is at $F000 and calls the second one at $D000.
    fn is_activision(&self) -> bool {
        let (first, second) = self.0.split_at(self.0.len() / 2);
        let calls = |bank: &[u8], page: u8| {
            bank.windows(3)
                .filter(|w| w[0] == JSR && w[2] & 0xF0 == page)
                .count()
        };
        first[first.len() - 3] & 0xF0 == 0xF0
            && calls(first, 0xD0) != 0
            && calls(second, 0xD0) > calls(second, 0xF0)
    }

    /// Dumps show the RAM area of a bank as garbage that reads the same at
    /// the write and read addresses.
    fn has_ram(&self, size: usize) -> bool {
        self.0
            .as_chunks::<0x1000>()
            .0
            .iter()
            .all(|bank| bank[..size] == bank[size..2 * size])
    }

    /// Different addresses in the window that the code accesses
    fn distinct(&self, range: RangeInclusive<u16>) -> usize {
        let mut addresses: Vec<u16> = self
            .operands()
            .filter(|&addr| addr & 0x1000 != 0)
            .map(|addr| addr & 0x1FFF)
            .filter(|addr| range.contains(addr))
            .collect();
        addresses.sort_unstable();
        addresses.dedup();
        addresses.len()
    }

    /// The image consists of different programs of the same size that were
    /// all made for the same addresses.
    fn is_multicart(&self, size: usize) -> bool {
        let programs: Vec<&[u8]> = self.0.chunks(size).collect();
        let vector = |program: &[u8]| u16::from_le_bytes([program[size - 4], program[size - 3]]);
        let origin = vector(programs[0]) & 0xE000;
        programs.iter().enumerate().all(|(i, program)| {
            let vector = vector(program);
            vector & 0x1000 != 0
                && vector & 0xE000 == origin
                && program[vector as usize & (size - 1)] != 0xFF
                && !programs[..i].contains(program)
        })
    }
}

/// Boards whose ARM driver is part of the image and has its name in it
pub fn detect_harmony(image: &[u8]) -> Option<Scheme> {
    if image.len() < dpc_plus::IMAGE_SIZE {
        return None;
    }
    if let Some(version) = CdfVersion::detect(image) {
        return Some(Scheme::Cdf { version });
    }
    let named = image.len() == dpc_plus::IMAGE_SIZE && Code(image).count(b"DPC+") >= 2;
    named.then_some(Scheme::DpcPlus)
}

/// Whether a program looks for a light gun in a port. To find the column it
/// has to read the sensor (INPT4 or INPT5) all along the line, which is only
/// fast enough with a series of BIT and BPL instructions.
pub fn reads_light_gun(image: &[u8], port: usize) -> bool {
    const BIT: u8 = 0x24;
    const BPL: u8 = 0x10;
    const SERIES: usize = 4;
    let input = 0x0C + port as u8;
    image.windows(4 * SERIES).any(|code| {
        code.as_chunks::<4>()
            .0
            .iter()
            .all(|op| op[0] == BIT && op[1] & 0x0F == input && op[1] < 0x40 && op[2] == BPL)
    })
}

/// Whether a program says that it wants a QuadTari in a port. Those of Champ Games and
/// RobotWar have the word in the numbers of their own letters.
pub fn wants_quadtari(image: &[u8], port: usize) -> bool {
    const BOTH: [[u8; 8]; 3] = [
        *b"QUADTARI",
        [0x1B, 0x1F, 0x0B, 0x0E, 0x1E, 0x0B, 0x1C, 0x13],
        [0x1C, 0x20, 0x0C, 0x0F, 0x1F, 0x0C, 0x1D, 0x14],
    ];
    let code = Code(image);
    let one = [b"QUADL", b"QUADR"][port & 1];
    BOTH.iter().any(|word| code.contains(word)) || code.contains(one)
}

pub fn detect(image: &[u8]) -> Scheme {
    if let Some(scheme) = detect_harmony(image) {
        return scheme;
    }
    let code = Code(image);
    let len = image.len();
    if len.is_multiple_of(supercharger::LOAD_SIZE) || len == 0x1800 {
        return Scheme::Supercharger;
    }
    // The homebrew boards say what they are
    if code.contains(b"TJ3E") {
        return Scheme::TigervisionPlus;
    }
    match len {
        0..=0x1000 => detect_4k(&code),
        0x1001..=0x2000 => detect_8k(&code),
        dpc::IMAGE_SIZE..=0x2900 => Scheme::Dpc,
        0x2001..=0x3000 => {
            if code.references(0x1FF8..=0x1FFA) == 0 && code.references(0x1FE0..=0x1FEB) >= 2 {
                Scheme::E7
            } else {
                Scheme::Fa
            }
        }
        0x3001..=0x4000 => detect_16k(&code),
        0x4001..=0x7000 => Scheme::Fa2,
        // Without the driver
        0x7400 => Scheme::DpcPlus,
        0x7001..=0x8000 => match detect_tigervision(&code) {
            Some(scheme) => scheme,
            None if code.has_ram(0x80) => Scheme::F4Ram,
            None => Scheme::F4,
        },
        0x8001..=0x10000 => detect_64k(&code),
        0x10001..=0x20000 => detect_large(&code, Scheme::Df, Scheme::DfRam, 0x1FC0..=0x1FDF),
        _ => detect_large(&code, Scheme::Bf, Scheme::BfRam, 0x1F80..=0x1FBF),
    }
}

fn detect_4k(code: &Code) -> Scheme {
    // CommaVid games clear their RAM, which is written at $F400-$F7FF. The
    // lower half of a 4 KB image is unused.
    let lower = &code.0[..code.0.len() / 2];
    let clears_ram = [[0x9D, 0xFF, 0xF3], [0x9D, 0x00, 0xF4], [0x99, 0x00, 0xF4]]
        .iter()
        .any(|store| code.contains(store));
    if clears_ram && (code.0.len() <= 0x800 || lower.iter().all(|&b| b == lower[0])) {
        Scheme::CommaVid
    } else if code.0.len() == 0x1000 && code.has_ram(0x80) && code.references(0x1000..=0x107F) != 0
    {
        Scheme::PlainRam
    } else {
        Scheme::Plain
    }
}

/// Tigervision's scheme and its successor with RAM
fn detect_tigervision(code: &Code) -> Option<Scheme> {
    let rom = code.zero_page_stores(0x3F);
    let ram = code.zero_page_stores(0x3E);
    if rom >= 2 && ram >= 1 {
        Some(Scheme::TigervisionRam)
    } else if rom >= 2 {
        Some(Scheme::Tigervision)
    } else {
        None
    }
}

fn detect_8k(code: &Code) -> Scheme {
    let f8 = code.references(0x1FF8..=0x1FF9);
    let ua = code.references_low(&[0x0220, 0x0240, 0x02C0, 0x1FA0, 0x1FC0]);
    if code.0.len() == 0x2000 && code.has_ram(0x80) && f8 != 0 {
        return Scheme::F8Ram;
    }
    let both_banks = code.distinct(0x1FF8..=0x1FF9) == 2;
    let slices = [0x1FE0, 0x1FE8, 0x1FF0].map(|first| code.distinct(first..=first + 7));
    if !both_banks {
        if slices.iter().all(|&n| n != 0) && slices.iter().sum::<usize>() >= 5 {
            return Scheme::E0;
        }
        if let Some(scheme) = detect_tigervision(code) {
            return scheme;
        }
        if code.is_activision() {
            return Scheme::Fe;
        }
    }
    if f8 >= 2 {
        return Scheme::F8;
    }
    if code.distinct(0x1FE0..=0x1FE7) >= 3 && code.references(0x1FE8..=0x1FEB) >= 1 {
        return Scheme::E7;
    }
    if ua >= 2 {
        return Scheme::Ua;
    }
    if code.references_low(&[0x0800, 0x0840]) >= 2 {
        return Scheme::Econobanking;
    }
    if code.references_low(&[0x06A0, 0x06C0]) >= 2 {
        return Scheme::Fotomania;
    }
    if code.0[0x30..0x40] != code.0[0x40..0x50] && code.contains(&[0xA5, 0x39, 0x4C]) {
        return Scheme::Wickstead;
    }
    Scheme::F8
}

fn detect_16k(code: &Code) -> Scheme {
    let f6 = code.references(0x1FF6..=0x1FF9);
    if code.has_ram(0x80) && f6 != 0 {
        return Scheme::F6Ram;
    }
    if code.distinct(0x1FF6..=0x1FF9) < 2 && code.distinct(0x1FE0..=0x1FE7) >= 3 {
        return Scheme::E7;
    }
    if f6 >= 2 {
        if code.references(0x1FF0..=0x1FF1) >= 2 && code.references(0x1FF6..=0x1FF7) == 0 {
            return Scheme::Jane;
        }
        return Scheme::F6;
    }
    if let Some(scheme) = detect_tigervision(code) {
        return scheme;
    }
    if f6 == 0 && code.0.len() == 0x4000 && code.is_multicart(0x800) {
        return Scheme::Multicart { games: 8 };
    }
    Scheme::F6
}

fn detect_64k(code: &Code) -> Scheme {
    if code.contains(b"EFSC") {
        return Scheme::EfRam;
    }
    if code.contains(b"EFEF") {
        return Scheme::Ef;
    }
    if let Some(scheme) = detect_tigervision(code) {
        return scheme;
    }
    if code.references_low(&[0x080D, 0x081D, 0x082D, 0x083D]) >= 2 {
        return Scheme::X07;
    }
    let ef = code.references(0x1FE0..=0x1FEF);
    let f0 = code.references(0x1FF0..=0x1FF0);
    // That many small programs are no coincidence
    for (size, likely) in [(0x800, true), (0x1000, ef < 2 && f0 < 2)] {
        if likely && code.0.len() == 0x10000 && code.is_multicart(size) {
            return Scheme::Multicart {
                games: (0x10000 / size) as u8,
            };
        }
    }
    if f0 > ef {
        Scheme::F0
    } else if code.has_ram(0x80) {
        Scheme::EfRam
    } else {
        Scheme::Ef
    }
}

/// 128 KB and more
fn detect_large(
    code: &Code,
    plain: Scheme,
    with_ram: Scheme,
    hotspots: RangeInclusive<u16>,
) -> Scheme {
    if let Some(scheme) = detect_tigervision(code) {
        return scheme;
    }
    if code.references(hotspots) < 2 {
        let superbanking: Vec<u16> = (0x0800..0x0840).collect();
        if code.references_low(&superbanking) >= 2 {
            return Scheme::Superbanking;
        }
    }
    if code.has_ram(0x80) {
        with_ram
    } else {
        plain
    }
}

//! SM5xx disassembler.

use super::{Model, Sm5xx};

impl Sm5xx {
    /// Disassemble the instruction at `address`. Returns the text and the
    /// bytes, which are not adjacent in ROM (see [`Sm5xx`]).
    pub fn disassemble(&self, address: u16) -> (String, Vec<u8>) {
        let op = self.read_rom(address);
        let mut bytes = vec![op];
        let mut arg = 0;
        if self.has_argument(op) {
            arg = self.read_rom(Self::next_pc(address));
            bytes.push(arg);
        }
        let text = match self.model {
            Model::Sm500 | Model::Sm5a => sm500(self.model, op, arg),
            Model::Sm510 => sm510(op, arg),
            Model::Sm511 | Model::Sm512 => sm511(op, arg),
        };
        (text, bytes)
    }
}

fn long_target(page: u8, arg: u8) -> String {
    let target = u16::from(arg >> 6) << 10 | u16::from(page) << 6 | u16::from(arg & 0x3F);
    format!("${target:03X}")
}

/// Opcodes with the same meaning on every chip.
fn common(op: u8, arg: u8) -> Option<String> {
    let bit = op & 3;
    let nibble = op & 0xF;
    Some(match op {
        0x04..=0x07 => format!("RM {bit}"),
        0x08 => "ADD".into(),
        0x0A => "COMA".into(),
        0x0B => "EXBLA".into(),
        0x0C..=0x0F => format!("SM {bit}"),
        0x10..=0x13 => format!("EXC {bit}"),
        0x14..=0x17 => format!("EXCI {bit}"),
        0x18..=0x1B => format!("LDA {bit}"),
        0x1C..=0x1F => format!("EXCD {bit}"),
        0x20..=0x2F => format!("LAX {nibble}"),
        0x30..=0x3F => format!("ADX {nibble}"),
        0x40..=0x4F => format!("LB {nibble}"),
        0x51 => "TB".into(),
        0x52 => "TC".into(),
        0x53 => "TAM".into(),
        0x54..=0x57 => format!("TMI {bit}"),
        0x58 => "TIS".into(),
        0x5A => "TA0".into(),
        0x5B => "TABL".into(),
        0x5F => format!("LBL ${arg:02X}"),
        0x62 => "WR".into(),
        0x63 => "WS".into(),
        0x64 => "INCB".into(),
        0x65 => "IDIV".into(),
        0x66 => "RC".into(),
        0x67 => "SC".into(),
        0x6C => "DECB".into(),
        _ => return None,
    })
}

/// Opcodes shared by the SM510 and SM511.
fn sm51x(op: u8, arg: u8) -> String {
    match op {
        0x02 => "SBM".into(),
        0x03 => "ATPL".into(),
        0x09 => "ADD11".into(),
        0x59 => "ATL".into(),
        0x5D => "CEND".into(),
        0x5E => "TAL".into(),
        0x6E => "RTN0".into(),
        0x6F => "RTN1".into(),
        0x70..=0x7F => format!("TL {}", long_target(op & 0xF, arg)),
        0x80..=0xBF => format!("T ${:02X}", op & 0x3F),
        0xC0..=0xFF => format!("TM ${:02X}", op & 0x3F),
        _ => common(op, arg).unwrap_or_else(|| format!("? ${op:02X}")),
    }
}

fn sm510(op: u8, arg: u8) -> String {
    match op {
        0x00 => "SKIP".into(),
        0x01 => "ATBP".into(),
        0x60 => "ATFC".into(),
        0x61 => "ATR".into(),
        0x68 => "TF1".into(),
        0x69 => "TF4".into(),
        0x6A => "KTA".into(),
        0x6B => "ROT".into(),
        0x6D => "BDC".into(),
        0x7C..=0x7F => format!("TML {}", long_target(op & 3, arg)),
        _ => sm51x(op, arg),
    }
}

fn sm511(op: u8, arg: u8) -> String {
    match op {
        0x00 => "ROT".into(),
        0x01 => "DTA".into(),
        0x50 => "KTA".into(),
        0x5C => "ATX".into(),
        0x60 => match arg {
            0x30 => "RME".into(),
            0x31 => "SME".into(),
            0x32 => "TMEL".into(),
            0x33 => "ATFC".into(),
            0x34 => "BDC".into(),
            0x35 => "ATBP".into(),
            0x36 => "CLKHI".into(),
            0x37 => "CLKLO".into(),
            _ => format!("? $60{arg:02X}"),
        },
        0x61 => format!("PRE ${arg:02X}"),
        0x68..=0x6B => format!("TML {}", long_target(op & 3, arg)),
        0x6D => "PTW".into(),
        _ => sm51x(op, arg),
    }
}

fn sm500(model: Model, op: u8, arg: u8) -> String {
    let sm5a = model == Model::Sm5a;
    match op {
        0x00 => "SKIP".into(),
        0x01 => "ATR".into(),
        0x02 if sm5a => "SBM".into(),
        0x02 => "EXKSA".into(),
        0x03 => "ATBP".into(),
        0x09 => "ADDC".into(),
        0x30 if !sm5a => "ATS".into(),
        0x50 => "TA".into(),
        0x54..=0x57 => format!("TM {}", op & 3),
        0x58 => "TG".into(),
        0x59 => "PTW".into(),
        0x5C => "TW".into(),
        0x5D => "DTW".into(),
        0x5E => match arg {
            0x00 => "CEND".into(),
            0x04 => "DTA".into(),
            _ => format!("? $5E{arg:02X}"),
        },
        0x60 => "COMCN".into(),
        0x61 => "PDTW".into(),
        0x68 => "RMF".into(),
        0x69 => "SMF".into(),
        0x6A => "KTA".into(),
        0x6B if sm5a => "RBM".into(),
        0x6B => "EXKFA".into(),
        0x6D => "COMCB".into(),
        0x6E => "RTN".into(),
        0x6F => "RTNS".into(),
        0x70..=0x7F => format!("SSR {}", op & 0xF),
        0x80..=0xBF => format!("TR ${:02X}", op & 0x3F),
        0xC0..=0xFF => format!("TRS ${:02X}", op & 0x3F),
        _ => common(op, arg).unwrap_or_else(|| format!("? ${op:02X}")),
    }
}

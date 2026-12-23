//! Motorola 68000 disassembler
//!
//! Knows the whole instruction set of the 68000. Words that are not an
//! instruction come out as `DC.W`.

use crate::debug::DisassembledInstruction;

/// Reads the words of an instruction
struct Words<'a> {
    fetch: &'a mut dyn FnMut(u32) -> u16,
    address: u32,
    bytes: Vec<u8>,
}

impl Words<'_> {
    /// Address of the next word
    fn position(&self) -> u32 {
        self.address.wrapping_add(self.bytes.len() as u32)
    }

    fn word(&mut self) -> u16 {
        let position = self.position();
        let word = (self.fetch)(position & 0xFF_FFFF);
        self.bytes.extend(word.to_be_bytes());
        word
    }

    fn long(&mut self) -> u32 {
        let high = self.word() as u32;
        high << 16 | self.word() as u32
    }

    /// An immediate operand: size 0 is a byte, 1 a word and 2 a long.
    fn immediate(&mut self, size: u16) -> String {
        match size {
            0 => format!("#${:02X}", self.word() & 0xFF),
            1 => format!("#${:04X}", self.word()),
            _ => format!("#${:08X}", self.long()),
        }
    }

    /// An effective address, or `None` if its kind is not in `allowed`
    fn operand(&mut self, op: u16, size: u16, allowed: u16) -> Option<String> {
        let (mode, reg) = (op >> 3 & 7, op & 7);
        let kind = if mode == 7 { 7 + reg } else { mode };
        if kind > 11 || allowed >> kind & 1 == 0 {
            return None;
        }
        let base = self.position();
        Some(match kind {
            0 => format!("D{reg}"),
            1 => address_register(reg),
            2 => format!("({})", address_register(reg)),
            3 => format!("({})+", address_register(reg)),
            4 => format!("-({})", address_register(reg)),
            5 => {
                let offset = self.word() as i16;
                format!("({},{})", signed(offset), address_register(reg))
            }
            6 => {
                let word = self.word();
                let offset = signed(word as i8 as i16);
                format!("({offset},{},{})", address_register(reg), index(word))
            }
            7 => format!("(${:06X}).W", self.word() as i16 as u32 & 0xFF_FFFF),
            8 => format!("(${:06X}).L", self.long() & 0xFF_FFFF),
            9 => {
                let target = base.wrapping_add(self.word() as i16 as u32);
                format!("(${:06X},PC)", target & 0xFF_FFFF)
            }
            10 => {
                let word = self.word();
                let target = base.wrapping_add(word as i8 as u32) & 0xFF_FFFF;
                format!("(${target:06X},PC,{})", index(word))
            }
            _ => self.immediate(size),
        })
    }
}

// Sets of addressing modes, one bit for each kind
const ALL: u16 = 0xFFF;
const DATA: u16 = ALL & !2;
const ALTERABLE: u16 = 0x1FF;
const DATA_ALTERABLE: u16 = ALTERABLE & !2;
const MEMORY_ALTERABLE: u16 = ALTERABLE & !3;
const CONTROL: u16 = 0x7E4;

const CONDITIONS: [&str; 16] = [
    "T", "F", "HI", "LS", "CC", "CS", "NE", "EQ", "VC", "VS", "PL", "MI", "GE", "LT", "GT", "LE",
];
const SIZES: [&str; 3] = [".B", ".W", ".L"];

fn address_register(reg: u16) -> String {
    match reg & 7 {
        7 => "SP".to_string(),
        reg => format!("A{reg}"),
    }
}

fn signed(val: i16) -> String {
    let sign = if val < 0 { "-" } else { "" };
    format!("{sign}${:X}", val.unsigned_abs())
}

fn index(word: u16) -> String {
    let reg = word >> 12 & 7;
    let name = if word & 0x8000 != 0 {
        address_register(reg)
    } else {
        format!("D{reg}")
    };
    format!("{name}.{}", if word & 0x800 != 0 { 'L' } else { 'W' })
}

/// The register list of MOVEM. Bit 0 is D0, and bit 15 is A7.
fn register_list(list: u16) -> String {
    let mut parts = Vec::new();
    for (letter, bits) in [('D', list & 0xFF), ('A', list >> 8)] {
        let mut n = 0;
        while n < 8 {
            if bits >> n & 1 == 0 {
                n += 1;
                continue;
            }
            let first = n;
            while n < 8 && bits >> n & 1 != 0 {
                n += 1;
            }
            parts.push(if n - first == 1 {
                format!("{letter}{first}")
            } else {
                format!("{letter}{first}-{letter}{}", n - 1)
            });
        }
    }
    if parts.is_empty() {
        return "#0".to_string();
    }
    parts.join("/")
}

/// Text of an instruction, or `None` if it is not one
fn decode(op: u16, words: &mut Words) -> Option<String> {
    let upper = op >> 9 & 7;
    let size = op >> 6 & 3;
    let suffix = SIZES.get(size as usize).copied();
    Some(match op >> 12 {
        0x0 => return decode_0(op, words),
        0x1..=0x3 => {
            let size = [0, 0, 2, 1][op as usize >> 12];
            let source = words.operand(op, size, if size == 0 { DATA } else { ALL })?;
            let target = op >> 3 & 0x38 | upper;
            let allowed = if size == 0 { DATA_ALTERABLE } else { ALTERABLE };
            let name = if target >> 3 == 1 { "MOVEA" } else { "MOVE" };
            let target = words.operand(target, size, allowed)?;
            format!("{name}{} {source},{target}", SIZES[size as usize])
        }
        0x4 => return decode_4(op, words),
        0x5 => {
            let condition = CONDITIONS[op as usize >> 8 & 15];
            let Some(suffix) = suffix else {
                if op >> 3 & 7 == 1 {
                    let base = words.position();
                    let target = base.wrapping_add(words.word() as i16 as u32) & 0xFF_FFFF;
                    let condition = if condition == "F" { "RA" } else { condition };
                    return Some(format!("DB{condition} D{},${target:06X}", op & 7));
                }
                let operand = words.operand(op, 0, DATA_ALTERABLE)?;
                return Some(format!("S{condition} {operand}"));
            };
            let allowed = if size == 0 { DATA_ALTERABLE } else { ALTERABLE };
            let operand = words.operand(op, size, allowed)?;
            let name = if op & 0x100 == 0 { "ADDQ" } else { "SUBQ" };
            let val = if upper == 0 { 8 } else { upper };
            format!("{name}{suffix} #{val},{operand}")
        }
        0x6 => {
            let name = match op >> 8 & 15 {
                0 => "RA",
                1 => "SR",
                n => CONDITIONS[n as usize],
            };
            let base = words.position();
            let (suffix, offset) = if op & 0xFF == 0 {
                (".W", words.word() as i16)
            } else {
                (".S", op as i8 as i16)
            };
            let target = base.wrapping_add(offset as u32) & 0xFF_FFFF;
            format!("B{name}{suffix} ${target:06X}")
        }
        0x7 if op & 0x100 == 0 => format!("MOVEQ #${:02X},D{upper}", op & 0xFF),
        0x8 => match suffix {
            None => divide_or_multiply(op, "DIV", words)?,
            Some(_) if op & 0x1F0 == 0x100 => two_registers(op, "SBCD", ""),
            Some(_) => data_register(op, "OR", words)?,
        },
        0x9 | 0xD => {
            let name = if op >> 12 == 9 { "SUB" } else { "ADD" };
            match suffix {
                None => to_address_register(op, name, words)?,
                Some(suffix) if op & 0x130 == 0x100 => {
                    two_registers(op, &format!("{name}X"), suffix)
                }
                Some(_) => data_register(op, name, words)?,
            }
        }
        0xB => match suffix {
            None => to_address_register(op, "CMP", words)?,
            Some(_) if op & 0x100 == 0 => data_register(op, "CMP", words)?,
            Some(suffix) if op & 0x38 == 8 => {
                let (from, to) = (address_register(op), address_register(upper));
                format!("CMPM{suffix} ({from})+,({to})+")
            }
            Some(suffix) => {
                let operand = words.operand(op, size, DATA_ALTERABLE)?;
                format!("EOR{suffix} D{upper},{operand}")
            }
        },
        0xC => match op & 0x1F8 {
            0x140 => format!("EXG D{upper},D{}", op & 7),
            0x148 => format!("EXG {},{}", address_register(upper), address_register(op)),
            0x188 => format!("EXG D{upper},{}", address_register(op)),
            0x100 | 0x108 => two_registers(op, "ABCD", ""),
            _ if suffix.is_none() => divide_or_multiply(op, "MUL", words)?,
            _ => data_register(op, "AND", words)?,
        },
        0xE => {
            const NAMES: [&str; 4] = ["AS", "LS", "ROX", "RO"];
            let direction = if op & 0x100 != 0 { 'L' } else { 'R' };
            let Some(suffix) = suffix else {
                let name = NAMES.get(upper as usize)?;
                let operand = words.operand(op, 1, MEMORY_ALTERABLE)?;
                return Some(format!("{name}{direction}.W {operand}"));
            };
            let name = NAMES[op as usize >> 3 & 3];
            let reg = op & 7;
            match (op & 0x20 != 0, upper) {
                (true, n) => format!("{name}{direction}{suffix} D{n},D{reg}"),
                (false, 0) => format!("{name}{direction}{suffix} #8,D{reg}"),
                (false, n) => format!("{name}{direction}{suffix} #{n},D{reg}"),
            }
        }
        _ => return None,
    })
}

fn divide_or_multiply(op: u16, name: &str, words: &mut Words) -> Option<String> {
    let sign = if op & 0x100 != 0 { 'S' } else { 'U' };
    let operand = words.operand(op, 1, DATA)?;
    Some(format!("{name}{sign}.W {operand},D{}", op >> 9 & 7))
}

/// Two data registers, or two operands with predecrement
fn two_registers(op: u16, name: &str, suffix: &str) -> String {
    let (from, to) = (op & 7, op >> 9 & 7);
    if op & 8 == 0 {
        return format!("{name}{suffix} D{from},D{to}");
    }
    let (from, to) = (address_register(from), address_register(to));
    format!("{name}{suffix} -({from}),-({to})")
}

fn to_address_register(op: u16, name: &str, words: &mut Words) -> Option<String> {
    let size = if op & 0x100 == 0 { 1 } else { 2 };
    let operand = words.operand(op, size, ALL)?;
    let target = address_register(op >> 9);
    Some(format!(
        "{name}A{} {operand},{target}",
        SIZES[size as usize]
    ))
}

/// An operation between a data register and an operand, in either direction
fn data_register(op: u16, name: &str, words: &mut Words) -> Option<String> {
    let (reg, size) = (op >> 9 & 7, op >> 6 & 3);
    let suffix = SIZES[size as usize];
    if op & 0x100 != 0 {
        let operand = words.operand(op, size, MEMORY_ALTERABLE)?;
        return Some(format!("{name}{suffix} D{reg},{operand}"));
    }
    let is_logic = matches!(name, "OR" | "AND");
    let allowed = if is_logic || size == 0 { DATA } else { ALL };
    let operand = words.operand(op, size, allowed)?;
    Some(format!("{name}{suffix} {operand},D{reg}"))
}

fn decode_0(op: u16, words: &mut Words) -> Option<String> {
    const BITS: [&str; 4] = ["BTST", "BCHG", "BCLR", "BSET"];
    let (upper, size) = (op >> 9 & 7, op >> 6 & 3);
    if op & 0x138 == 0x108 {
        let suffix = if op & 0x40 == 0 { ".W" } else { ".L" };
        let offset = signed(words.word() as i16);
        let memory = format!("({offset},{})", address_register(op));
        return Some(if op & 0x80 == 0 {
            format!("MOVEP{suffix} {memory},D{upper}")
        } else {
            format!("MOVEP{suffix} D{upper},{memory}")
        });
    }
    if op & 0x100 != 0 || upper == 4 {
        let (bit, readable) = if op & 0x100 != 0 {
            (format!("D{upper}"), DATA)
        } else {
            (format!("#{}", words.word() & 0xFF), DATA & !0x800)
        };
        let allowed = if size == 0 { readable } else { DATA_ALTERABLE };
        let operand = words.operand(op, 0, allowed)?;
        return Some(format!("{} {bit},{operand}", BITS[size as usize]));
    }
    let name = match upper {
        0 => "ORI",
        1 => "ANDI",
        2 => "SUBI",
        3 => "ADDI",
        5 => "EORI",
        6 => "CMPI",
        _ => return None,
    };
    let suffix = SIZES.get(size as usize)?;
    if op & 0x3F == 0x3C && size < 2 && matches!(upper, 0 | 1 | 5) {
        let target = if size == 0 { "CCR" } else { "SR" };
        return Some(format!("{name} {},{target}", words.immediate(size)));
    }
    let val = words.immediate(size);
    let operand = words.operand(op, size, DATA_ALTERABLE)?;
    Some(format!("{name}{suffix} {val},{operand}"))
}

fn decode_4(op: u16, words: &mut Words) -> Option<String> {
    let (upper, size) = (op >> 9 & 7, op >> 6 & 3);
    let suffix = SIZES.get(size as usize).copied();
    let reg = op & 7;
    if op & 0x100 != 0 {
        return match size {
            3 => {
                let operand = words.operand(op, 2, CONTROL)?;
                Some(format!("LEA {operand},{}", address_register(upper)))
            }
            2 => {
                let operand = words.operand(op, 1, DATA)?;
                Some(format!("CHK.W {operand},D{upper}"))
            }
            _ => None,
        };
    }
    Some(match (upper, suffix) {
        (0, None) => format!("MOVE SR,{}", words.operand(op, 1, DATA_ALTERABLE)?),
        (2, None) => format!("MOVE {},CCR", words.operand(op, 1, DATA)?),
        (3, None) => format!("MOVE {},SR", words.operand(op, 1, DATA)?),
        (0..=3, Some(suffix)) => {
            let name = ["NEGX", "CLR", "NEG", "NOT"][upper as usize];
            format!(
                "{name}{suffix} {}",
                words.operand(op, size, DATA_ALTERABLE)?
            )
        }
        (4, _) => match (size, op >> 3 & 7) {
            (0, _) => format!("NBCD {}", words.operand(op, 0, DATA_ALTERABLE)?),
            (1, 0) => format!("SWAP D{reg}"),
            (1, _) => format!("PEA {}", words.operand(op, 2, CONTROL)?),
            (2, 0) => format!("EXT.W D{reg}"),
            (_, 0) => format!("EXT.L D{reg}"),
            (_, mode) => {
                let list = words.word();
                let list = if mode == 4 { list.reverse_bits() } else { list };
                let operand = words.operand(op, 1, CONTROL & ALTERABLE | 0x10)?;
                let suffix = SIZES[size as usize - 1];
                format!("MOVEM{suffix} {},{operand}", register_list(list))
            }
        },
        (5, Some(suffix)) => format!("TST{suffix} {}", words.operand(op, size, DATA_ALTERABLE)?),
        (5, None) => format!("TAS {}", words.operand(op, 0, DATA_ALTERABLE)?),
        (6, _) if size >= 2 => {
            let list = words.word();
            let operand = words.operand(op, 1, CONTROL | 8)?;
            let suffix = SIZES[size as usize - 1];
            format!("MOVEM{suffix} {operand},{}", register_list(list))
        }
        (7, _) if size == 2 => format!("JSR {}", words.operand(op, 2, CONTROL)?),
        (7, _) if size == 3 => format!("JMP {}", words.operand(op, 2, CONTROL)?),
        (7, _) if size == 1 => match op >> 3 & 7 {
            0 | 1 => format!("TRAP #{}", op & 15),
            2 => {
                let offset = signed(words.word() as i16);
                format!("LINK {},#{offset}", address_register(reg))
            }
            3 => format!("UNLK {}", address_register(reg)),
            4 => format!("MOVE {},USP", address_register(reg)),
            5 => format!("MOVE USP,{}", address_register(reg)),
            6 => match reg {
                0 => "RESET".to_string(),
                1 => "NOP".to_string(),
                2 => format!("STOP #${:04X}", words.word()),
                3 => "RTE".to_string(),
                5 => "RTS".to_string(),
                6 => "TRAPV".to_string(),
                7 => "RTR".to_string(),
                _ => return None,
            },
            _ => return None,
        },
        _ => return None,
    })
}

/// Disassemble the instruction at `address`. `fetch` reads a word.
pub fn disassemble_68000(
    fetch: &mut dyn FnMut(u32) -> u16,
    address: u32,
) -> DisassembledInstruction {
    let mut words = Words {
        fetch,
        address,
        bytes: Vec::with_capacity(10),
    };
    let op = words.word();
    let text = decode(op, &mut words).unwrap_or_else(|| {
        words.bytes.truncate(2);
        if op == 0x4AFC {
            "ILLEGAL".to_string()
        } else {
            format!("DC.W ${op:04X}")
        }
    });
    DisassembledInstruction::new(address, words.bytes, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(code: &[u16]) -> String {
        let mut fetch = |addr: u32| {
            let n = (addr - 0x1000) as usize / 2;
            code.get(n).copied().unwrap_or(0)
        };
        let result = disassemble_68000(&mut fetch, 0x1000);
        assert_eq!(result.bytes.len(), code.len() * 2, "{}", result.mnemonic);
        result.mnemonic
    }

    #[test]
    fn instructions() {
        assert_eq!(text(&[0x4E71]), "NOP");
        assert_eq!(text(&[0x203C, 0x1234, 0x5678]), "MOVE.L #$12345678,D0");
        assert_eq!(text(&[0x33C0, 0x00C0, 0x0004]), "MOVE.W D0,($C00004).L");
        assert_eq!(text(&[0x41FA, 0x0010]), "LEA ($001012,PC),A0");
        assert_eq!(text(&[0x51C8, 0xFFFE]), "DBRA D0,$001000");
        assert_eq!(text(&[0x66FE]), "BNE.S $001000");
        assert_eq!(text(&[0x48E7, 0xFFFE]), "MOVEM.L D0-D7/A0-A6,-(SP)");
        assert_eq!(text(&[0x4CDF, 0x0101]), "MOVEM.L (SP)+,D0/A0");
        assert_eq!(text(&[0x1230, 0x98FE]), "MOVE.B (-$2,A0,A1.L),D1");
        assert_eq!(text(&[0xD181]), "ADDX.L D1,D0");
        assert_eq!(text(&[0xE588]), "LSL.L #2,D0");
        assert_eq!(text(&[0x46FC, 0x2700]), "MOVE #$2700,SR");
    }

    #[test]
    fn other_words() {
        assert_eq!(text(&[0xA000]), "DC.W $A000");
        assert_eq!(text(&[0x4AFC]), "ILLEGAL");
        // MOVE.B from an address register does not exist.
        assert_eq!(text(&[0x1008]), "DC.W $1008");
    }
}

//! HuC6280 disassembler (PC Engine / TurboGrafx-16)

use crate::debug::DisassembledInstruction;

/// Instructions that work on A, by the upper three bits of the opcode
const ACCUMULATOR: [&str; 8] = ["ORA", "AND", "EOR", "ADC", "STA", "LDA", "CMP", "SBC"];
/// Instructions that modify memory. Those at 4 and 5 are `STX` and `LDX`.
const MODIFY: [&str; 8] = ["ASL", "ROL", "LSR", "ROR", "STX", "LDX", "DEC", "INC"];
const BRANCHES: [&str; 8] = ["BPL", "BMI", "BVC", "BVS", "BCC", "BCS", "BNE", "BEQ"];

/// Addressing modes: the text for the operands and the number of bytes. In the text,
/// `b` is the first byte, `c` the second, `w` the word in the first two and `v` the
/// word after the first byte, `r` and `s` the targets of branches by the first and
/// second byte, and `x`, `y`, `z` the three words of a block transfer.
type Mode = (&'static str, usize);

const IMPLIED: Mode = ("", 1);
const IMMEDIATE: Mode = ("#$b", 2);
const ZERO_PAGE: Mode = ("<$b", 2);
const ZERO_PAGE_X: Mode = ("<$b, X", 2);
const ZERO_PAGE_Y: Mode = ("<$b, Y", 2);
const ABSOLUTE: Mode = ("$w", 3);
const ABSOLUTE_X: Mode = ("$w, X", 3);
const ABSOLUTE_Y: Mode = ("$w, Y", 3);
const RELATIVE: Mode = ("$r", 2);
const BLOCK: Mode = ("$x, $y, $z", 7);

/// The mode by the lower five bits of the opcode, where the table is regular
fn regular_mode(opcode: u8) -> Mode {
    match opcode & 0x1F {
        0x01 => ("[$b, X]", 2),
        0x11 => ("[$b], Y", 2),
        0x12 => ("[$b]", 2),
        0x09 => IMMEDIATE,
        0x04..=0x07 => ZERO_PAGE,
        0x14..=0x17 => ZERO_PAGE_X,
        0x0C..=0x0F => ABSOLUTE,
        0x19 => ABSOLUTE_Y,
        _ => ABSOLUTE_X,
    }
}

fn instruction(opcode: u8) -> (String, Mode) {
    let row = (opcode >> 5) as usize;
    let bit = opcode >> 4 & 7;
    let (name, mode) = match opcode {
        0x00 => ("BRK", IMMEDIATE),
        0x02 => ("SXY", IMPLIED),
        0x22 => ("SAX", IMPLIED),
        0x42 => ("SAY", IMPLIED),
        0x62 => ("CLA", IMPLIED),
        0x82 => ("CLX", IMPLIED),
        0xC2 => ("CLY", IMPLIED),
        0x03 => ("ST0", IMMEDIATE),
        0x13 => ("ST1", IMMEDIATE),
        0x23 => ("ST2", IMMEDIATE),
        0x43 => ("TMA", IMMEDIATE),
        0x53 => ("TAM", IMMEDIATE),
        0x73 => ("TII", BLOCK),
        0xC3 => ("TDD", BLOCK),
        0xD3 => ("TIN", BLOCK),
        0xE3 => ("TIA", BLOCK),
        0xF3 => ("TAI", BLOCK),
        0x83 => ("TST", ("#$b, <$c", 3)),
        0x93 => ("TST", ("#$b, $v", 4)),
        0xA3 => ("TST", ("#$b, <$c, X", 3)),
        0xB3 => ("TST", ("#$b, $v, X", 4)),
        0x04 | 0x0C => ("TSB", regular_mode(opcode)),
        0x14 => ("TRB", ZERO_PAGE),
        0x1C => ("TRB", ABSOLUTE),
        0x24 | 0x2C | 0x34 | 0x3C | 0x89 => ("BIT", regular_mode(opcode)),
        0x20 => ("JSR", ABSOLUTE),
        0x4C => ("JMP", ABSOLUTE),
        0x6C => ("JMP", ("[$w]", 3)),
        0x7C => ("JMP", ("[$w, X]", 3)),
        0x44 => ("BSR", RELATIVE),
        0x80 => ("BRA", RELATIVE),
        0x54 => ("CSL", IMPLIED),
        0xD4 => ("CSH", IMPLIED),
        0xF4 => ("SET", IMPLIED),
        0x40 => ("RTI", IMPLIED),
        0x60 => ("RTS", IMPLIED),
        0x64 | 0x74 => ("STZ", regular_mode(opcode)),
        0x9C => ("STZ", ABSOLUTE),
        0x9E => ("STZ", ABSOLUTE_X),
        0x84 | 0x8C | 0x94 => ("STY", regular_mode(opcode)),
        0xA0 => ("LDY", IMMEDIATE),
        0xA2 => ("LDX", IMMEDIATE),
        0xC0 => ("CPY", IMMEDIATE),
        0xE0 => ("CPX", IMMEDIATE),
        0xA4 | 0xAC | 0xB4 | 0xBC => ("LDY", regular_mode(opcode)),
        0xC4 | 0xCC => ("CPY", regular_mode(opcode)),
        0xE4 | 0xEC => ("CPX", regular_mode(opcode)),
        0x96 => ("STX", ZERO_PAGE_Y),
        0xB6 => ("LDX", ZERO_PAGE_Y),
        0xBE => ("LDX", ABSOLUTE_Y),
        0x0A | 0x2A | 0x4A | 0x6A => (MODIFY[row], ("A", 1)),
        0x1A => ("INC", ("A", 1)),
        0x3A => ("DEC", ("A", 1)),
        0x08 => ("PHP", IMPLIED),
        0x28 => ("PLP", IMPLIED),
        0x48 => ("PHA", IMPLIED),
        0x68 => ("PLA", IMPLIED),
        0x5A => ("PHY", IMPLIED),
        0x7A => ("PLY", IMPLIED),
        0xDA => ("PHX", IMPLIED),
        0xFA => ("PLX", IMPLIED),
        0x18 => ("CLC", IMPLIED),
        0x38 => ("SEC", IMPLIED),
        0x58 => ("CLI", IMPLIED),
        0x78 => ("SEI", IMPLIED),
        0xB8 => ("CLV", IMPLIED),
        0xD8 => ("CLD", IMPLIED),
        0xF8 => ("SED", IMPLIED),
        0x88 => ("DEY", IMPLIED),
        0xC8 => ("INY", IMPLIED),
        0xCA => ("DEX", IMPLIED),
        0xE8 => ("INX", IMPLIED),
        0x8A => ("TXA", IMPLIED),
        0x98 => ("TYA", IMPLIED),
        0x9A => ("TXS", IMPLIED),
        0xA8 => ("TAY", IMPLIED),
        0xAA => ("TAX", IMPLIED),
        0xBA => ("TSX", IMPLIED),
        _ => match opcode & 0x1F {
            0x10 => (BRANCHES[row], RELATIVE),
            0x01 | 0x05 | 0x09 | 0x0D | 0x11 | 0x12 | 0x15 | 0x19 | 0x1D => {
                (ACCUMULATOR[row], regular_mode(opcode))
            }
            0x06 | 0x0E | 0x16 | 0x1E => (MODIFY[row], regular_mode(opcode)),
            0x07 | 0x17 => {
                let name = ["RMB", "SMB"][(opcode >> 7) as usize];
                return (format!("{name}{bit}"), ZERO_PAGE);
            }
            0x0F | 0x1F => {
                let name = ["BBR", "BBS"][(opcode >> 7) as usize];
                return (format!("{name}{bit}"), ("<$b, $s", 3));
            }
            _ => ("NOP", IMPLIED),
        },
    };
    (name.to_string(), mode)
}

/// Disassemble the instruction at the start of `memory`, which is at `address`.
pub fn disassemble_huc6280(memory: &[u8], address: u32) -> Option<DisassembledInstruction> {
    let (name, (operands, length)) = instruction(*memory.first()?);
    let bytes = memory.get(..length)?;
    let byte = |n: usize| bytes.get(n).copied().unwrap_or(0);
    let word = |n: usize| format!("{:04X}", u16::from_le_bytes([byte(n), byte(n + 1)]));
    let target = |offset: u8| {
        let next = (address as u16).wrapping_add(length as u16);
        format!("{:04X}", next.wrapping_add_signed(offset as i8 as i16))
    };
    let mut text = name;
    if !operands.is_empty() {
        text.push(' ');
    }
    for letter in operands.chars() {
        match letter {
            'b' => text += &format!("{:02X}", byte(1)),
            'c' => text += &format!("{:02X}", byte(2)),
            'w' | 'x' => text += &word(1),
            'v' => text += &word(2),
            'y' => text += &word(3),
            'z' => text += &word(5),
            'r' => text += &target(byte(1)),
            's' => text += &target(byte(2)),
            letter => text.push(letter),
        }
    }
    Some(DisassembledInstruction::new(address, bytes.to_vec(), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions() {
        for (bytes, text) in [
            (&[0xEA][..], "NOP"),
            (&[0xA9, 0x12], "LDA #$12"),
            (&[0xB1, 0x12], "LDA [$12], Y"),
            (&[0xB2, 0x12], "LDA [$12]"),
            (&[0x81, 0x12], "STA [$12, X]"),
            (&[0x9D, 0x34, 0x12], "STA $1234, X"),
            (&[0xB6, 0x12], "LDX <$12, Y"),
            (&[0x86, 0x12], "STX <$12"),
            (&[0xDE, 0x34, 0x12], "DEC $1234, X"),
            (&[0x53, 0x80], "TAM #$80"),
            (&[0x13, 0x05], "ST1 #$05"),
            (&[0x80, 0xFE], "BRA $E000"),
            (&[0x9F, 0x12, 0x01], "BBS1 <$12, $E004"),
            (&[0x37, 0x12], "RMB3 <$12"),
            (&[0x93, 0x01, 0x34, 0x12], "TST #$01, $1234"),
            (
                &[0xE3, 0x00, 0x40, 0x02, 0x00, 0x20, 0x00],
                "TIA $4000, $0002, $0020",
            ),
        ] {
            let result = disassemble_huc6280(bytes, 0xE000).unwrap();
            assert_eq!(
                (result.mnemonic.as_str(), result.bytes.len()),
                (text, bytes.len())
            );
            // A part of an instruction is none.
            assert!(disassemble_huc6280(&bytes[..bytes.len() - 1], 0).is_none());
        }
    }

    #[test]
    fn lengths_agree_with_the_processor() {
        use crate::cpu_huc6280::{BusHuc6280, CpuHuc6280};

        struct Zeros(u8);
        impl BusHuc6280 for Zeros {
            fn read(&mut self, address: u32) -> u8 {
                self.peek(address)
            }
            fn write(&mut self, _: u32, _: u8) {}
            fn idle(&mut self) {}
            fn peek(&self, address: u32) -> u8 {
                // Transfers get a length of one.
                match address {
                    0x4000 => self.0,
                    0x4005 => 1,
                    _ => 0,
                }
            }
            fn interrupts(&self) -> u8 {
                0
            }
            fn set_high_speed(&mut self, _: bool) {}
        }
        for opcode in 0..=0xFF {
            // Jumps
            if matches!(opcode, 0x00 | 0x20 | 0x40 | 0x4C | 0x60 | 0x6C | 0x7C) {
                continue;
            }
            let mut cpu = CpuHuc6280::new(Zeros(opcode));
            cpu.regs.mpr = [2; 8];
            cpu.step();
            let memory = [opcode, 0, 0, 0, 0, 1, 0];
            let result = disassemble_huc6280(&memory, 0).unwrap();
            assert_eq!(cpu.regs.pc as usize, result.bytes.len(), "{opcode:02X}");
        }
    }
}

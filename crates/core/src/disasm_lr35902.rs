//! LR35902 (Game Boy CPU) disassembler

use crate::debug::DisassembledInstruction;

const REGISTERS: [&str; 8] = ["B", "C", "D", "E", "H", "L", "(HL)", "A"];
const PAIRS: [&str; 4] = ["BC", "DE", "HL", "SP"];
const STACK_PAIRS: [&str; 4] = ["BC", "DE", "HL", "AF"];
const POINTERS: [&str; 4] = ["(BC)", "(DE)", "(HL+)", "(HL-)"];
const CONDITIONS: [&str; 4] = ["NZ", "Z", "NC", "C"];
const ARITHMETIC: [&str; 8] = [
    "ADD A,", "ADC A,", "SUB", "SBC A,", "AND", "XOR", "OR", "CP",
];
const SHIFTS: [&str; 8] = ["RLC", "RRC", "RL", "RR", "SLA", "SRA", "SWAP", "SRL"];
const ACCUMULATOR: [&str; 8] = ["RLCA", "RRCA", "RLA", "RRA", "DAA", "CPL", "SCF", "CCF"];

/// Number of bytes of the instruction with this opcode
fn length(opcode: u8) -> usize {
    match opcode {
        0x01 | 0x11 | 0x21 | 0x31 | 0x08 => 3,
        0xC2 | 0xC3 | 0xCA | 0xD2 | 0xDA | 0xC4 | 0xCC | 0xCD | 0xD4 | 0xDC | 0xEA | 0xFA => 3,
        0x10 | 0x18 | 0x20 | 0x28 | 0x30 | 0x38 | 0xCB | 0xE0 | 0xF0 | 0xE8 | 0xF8 => 2,
        0x00..=0x3F if opcode & 7 == 6 => 2,
        0xC0..=0xFF if opcode & 7 == 6 => 2,
        _ => 1,
    }
}

/// Disassemble a single LR35902 instruction from memory
pub fn disassemble_lr35902(memory: &[u8], address: u32) -> Option<DisassembledInstruction> {
    let opcode = *memory.first()?;
    let bytes = memory.get(..length(opcode))?;
    let byte = bytes.get(1).copied().unwrap_or(0);
    let word = u16::from_le_bytes([byte, bytes.get(2).copied().unwrap_or(0)]);
    let target = (address as u16)
        .wrapping_add(2)
        .wrapping_add_signed(i16::from(byte as i8));

    // The opcode in octal: two bits, three bits and three bits
    let middle = usize::from(opcode >> 3 & 7);
    let low = usize::from(opcode & 7);
    let pair = middle >> 1;
    let condition = CONDITIONS[middle & 3];

    let mnemonic = match opcode {
        0x00 => "NOP".to_string(),
        0x08 => format!("LD (${word:04X}), SP"),
        0x10 => "STOP".to_string(),
        0x18 => format!("JR ${target:04X}"),
        0x20 | 0x28 | 0x30 | 0x38 => format!("JR {condition}, ${target:04X}"),
        0x76 => "HALT".to_string(),
        0x01..=0x3F => match (low, middle & 1) {
            (1, 0) => format!("LD {}, ${word:04X}", PAIRS[pair]),
            (1, _) => format!("ADD HL, {}", PAIRS[pair]),
            (2, 0) => format!("LD {}, A", POINTERS[pair]),
            (2, _) => format!("LD A, {}", POINTERS[pair]),
            (3, 0) => format!("INC {}", PAIRS[pair]),
            (3, _) => format!("DEC {}", PAIRS[pair]),
            (4, _) => format!("INC {}", REGISTERS[middle]),
            (5, _) => format!("DEC {}", REGISTERS[middle]),
            (6, _) => format!("LD {}, ${byte:02X}", REGISTERS[middle]),
            _ => ACCUMULATOR[middle].to_string(),
        },
        0x40..=0x7F => format!("LD {}, {}", REGISTERS[middle], REGISTERS[low]),
        0x80..=0xBF => format!("{} {}", ARITHMETIC[middle], REGISTERS[low]),
        0xC0 | 0xC8 | 0xD0 | 0xD8 => format!("RET {condition}"),
        0xC2 | 0xCA | 0xD2 | 0xDA => format!("JP {condition}, ${word:04X}"),
        0xC4 | 0xCC | 0xD4 | 0xDC => format!("CALL {condition}, ${word:04X}"),
        0xC1 | 0xD1 | 0xE1 | 0xF1 => format!("POP {}", STACK_PAIRS[pair]),
        0xC5 | 0xD5 | 0xE5 | 0xF5 => format!("PUSH {}", STACK_PAIRS[pair]),
        0xC3 => format!("JP ${word:04X}"),
        0xC9 => "RET".to_string(),
        0xCB => {
            let (operation, register) = (usize::from(byte >> 3 & 7), usize::from(byte & 7));
            let register = REGISTERS[register];
            match byte >> 6 {
                0 => format!("{} {register}", SHIFTS[operation]),
                1 => format!("BIT {operation}, {register}"),
                2 => format!("RES {operation}, {register}"),
                _ => format!("SET {operation}, {register}"),
            }
        }
        0xCD => format!("CALL ${word:04X}"),
        0xD9 => "RETI".to_string(),
        0xE0 => format!("LDH ($FF{byte:02X}), A"),
        0xF0 => format!("LDH A, ($FF{byte:02X})"),
        0xE2 => "LD (C), A".to_string(),
        0xF2 => "LD A, (C)".to_string(),
        0xE8 => format!("ADD SP, {}", byte as i8),
        0xF8 => format!("LD HL, SP{:+}", byte as i8),
        0xE9 => "JP HL".to_string(),
        0xF9 => "LD SP, HL".to_string(),
        0xEA => format!("LD (${word:04X}), A"),
        0xFA => format!("LD A, (${word:04X})"),
        0xF3 => "DI".to_string(),
        0xFB => "EI".to_string(),
        _ if low == 6 => format!("{} ${byte:02X}", ARITHMETIC[middle]),
        _ if low == 7 => format!("RST ${:02X}", opcode & 0x38),
        // These stop the CPU for good.
        _ => format!("DB ${opcode:02X}"),
    };
    Some(DisassembledInstruction::new(
        address,
        bytes.to_vec(),
        mnemonic,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(memory: &[u8]) -> String {
        let instruction = disassemble_lr35902(memory, 0x0150).unwrap();
        assert_eq!(instruction.bytes, memory);
        instruction.mnemonic
    }

    #[test]
    fn instructions_have_their_operands() {
        for (memory, expected) in [
            (&[0x00][..], "NOP"),
            (&[0x3E, 0x42], "LD A, $42"),
            (&[0x31, 0xFE, 0xFF], "LD SP, $FFFE"),
            (&[0x08, 0x00, 0xC0], "LD ($C000), SP"),
            (&[0x3A], "LD A, (HL-)"),
            (&[0x39], "ADD HL, SP"),
            (&[0x2B], "DEC HL"),
            (&[0x34], "INC (HL)"),
            (&[0x17], "RLA"),
            (&[0x47], "LD B, A"),
            (&[0x8E], "ADC A, (HL)"),
            (&[0xFE, 0x90], "CP $90"),
            (&[0x20, 0xFC], "JR NZ, $014E"),
            (&[0xC3, 0x00, 0x01], "JP $0100"),
            (&[0xDC, 0x34, 0x12], "CALL C, $1234"),
            (&[0xF5], "PUSH AF"),
            (&[0xEF], "RST $28"),
            (&[0xE0, 0x40], "LDH ($FF40), A"),
            (&[0xF8, 0xFE], "LD HL, SP-2"),
            (&[0xCB, 0x47], "BIT 0, A"),
            (&[0xCB, 0xCE], "SET 1, (HL)"),
            (&[0xCB, 0x37], "SWAP A"),
            (&[0xD3], "DB $D3"),
        ] {
            assert_eq!(text(memory), expected);
        }
    }

    #[test]
    fn only_the_opcodes_without_instruction_are_data() {
        let is_data = |opcode: &u8| text_of(*opcode).starts_with("DB");
        let unused: Vec<u8> = (0..=0xFF).filter(is_data).collect();
        assert_eq!(
            unused,
            [0xD3, 0xDB, 0xDD, 0xE3, 0xE4, 0xEB, 0xEC, 0xED, 0xF4, 0xFC, 0xFD]
        );
    }

    fn text_of(opcode: u8) -> String {
        disassemble_lr35902(&[opcode, 0, 0], 0).unwrap().mnemonic
    }

    #[test]
    fn an_instruction_that_is_cut_off_is_none() {
        assert!(disassemble_lr35902(&[], 0).is_none());
        assert!(disassemble_lr35902(&[0xCB], 0).is_none());
        assert!(disassemble_lr35902(&[0xC3, 0x00], 0).is_none());
    }
}

//! Disassembler for the SH-2

use crate::debug::DisassembledInstruction;

/// Disassemble the instruction `op` at `address`.
pub fn disassemble_sh2(op: u16, address: u32) -> DisassembledInstruction {
    let bytes = op.to_be_bytes().to_vec();
    DisassembledInstruction::new(address, bytes, mnemonic(op, address))
}

fn mnemonic(op: u16, address: u32) -> String {
    let n = op >> 8 & 15;
    let m = op >> 4 & 15;
    let d = op as u32 & 15;
    let imm = op as u32 & 0xFF;
    let simm = op as i8;
    let after = address.wrapping_add(4);
    let near = after.wrapping_add((simm as i32 * 2) as u32);
    let far = after.wrapping_add(((op << 4) as i16 >> 3) as u32);
    let undefined = || format!(".WORD ${op:04X}");
    // Operations with the operands Rm,Rn
    let two = |name: &str| format!("{name} R{m},R{n}");
    match op >> 12 {
        0x0 => match op & 15 {
            0x2 if m < 3 => format!("STC {},R{n}", ["SR", "GBR", "VBR"][m as usize]),
            0x3 if m == 0 => format!("BSRF R{n}"),
            0x3 if m == 2 => format!("BRAF R{n}"),
            0x4..=0x6 => format!("MOV.{} R{m},@(R0,R{n})", size(op & 3)),
            0x7 => two("MUL.L"),
            0x9 if m == 2 => format!("MOVT R{n}"),
            0xA if m < 3 => format!("STS {},R{n}", ["MACH", "MACL", "PR"][m as usize]),
            0xC..=0xE => format!("MOV.{} @(R0,R{m}),R{n}", size(op & 3)),
            0xF => format!("MAC.L @R{m}+,@R{n}+"),
            _ => match op {
                0x0008 => "CLRT",
                0x0018 => "SETT",
                0x0028 => "CLRMAC",
                0x0009 => "NOP",
                0x0019 => "DIV0U",
                0x000B => "RTS",
                0x001B => "SLEEP",
                0x002B => "RTE",
                _ => return undefined(),
            }
            .to_string(),
        },
        0x1 => format!("MOV.L R{m},@(${:X},R{n})", d * 4),
        0x2 => match op & 15 {
            0x3 => undefined(),
            0x0..=0x2 => format!("MOV.{} R{m},@R{n}", size(op & 3)),
            0x4..=0x6 => format!("MOV.{} R{m},@-R{n}", size(op & 3)),
            code => two([
                "DIV0S", "TST", "AND", "XOR", "OR", "CMP/STR", "XTRCT", "MULU.W", "MULS.W",
            ][code as usize - 7]),
        },
        0x3 => match op & 15 {
            0x1 | 0x9 => undefined(),
            code => two([
                "CMP/EQ", "", "CMP/HS", "CMP/GE", "DIV1", "DMULU.L", "CMP/HI", "CMP/GT", "SUB", "",
                "SUBC", "SUBV", "ADD", "DMULS.L", "ADDC", "ADDV",
            ][code as usize]),
        },
        0x4 => {
            if op & 15 == 15 {
                return format!("MAC.W @R{m}+,@R{n}+");
            }
            let system = ["MACH", "MACL", "PR"];
            let control = ["SR", "GBR", "VBR"];
            let which = m as usize;
            let name = match op & 0xFF {
                0x00 => "SHLL",
                0x01 => "SHLR",
                0x04 => "ROTL",
                0x05 => "ROTR",
                0x08 => "SHLL2",
                0x09 => "SHLR2",
                0x0B => return format!("JSR @R{n}"),
                0x10 => "DT",
                0x11 => "CMP/PZ",
                0x15 => "CMP/PL",
                0x18 => "SHLL8",
                0x19 => "SHLR8",
                0x1B => return format!("TAS.B @R{n}"),
                0x20 => "SHAL",
                0x21 => "SHAR",
                0x24 => "ROTCL",
                0x25 => "ROTCR",
                0x28 => "SHLL16",
                0x29 => "SHLR16",
                0x2B => return format!("JMP @R{n}"),
                0x02 | 0x12 | 0x22 => return format!("STS.L {},@-R{n}", system[which]),
                0x03 | 0x13 | 0x23 => return format!("STC.L {},@-R{n}", control[which]),
                0x06 | 0x16 | 0x26 => return format!("LDS.L @R{n}+,{}", system[which]),
                0x07 | 0x17 | 0x27 => return format!("LDC.L @R{n}+,{}", control[which]),
                0x0A | 0x1A | 0x2A => return format!("LDS R{n},{}", system[which]),
                0x0E | 0x1E | 0x2E => return format!("LDC R{n},{}", control[which]),
                _ => return undefined(),
            };
            format!("{name} R{n}")
        }
        0x5 => format!("MOV.L @(${:X},R{m}),R{n}", d * 4),
        0x6 => match op & 15 {
            0x0..=0x2 => format!("MOV.{} @R{m},R{n}", size(op & 3)),
            0x4..=0x6 => format!("MOV.{} @R{m}+,R{n}", size(op & 3)),
            code => two([
                "MOV", "", "", "", "NOT", "SWAP.B", "SWAP.W", "NEGC", "NEG", "EXTU.B", "EXTU.W",
                "EXTS.B", "EXTS.W",
            ][code as usize - 3]),
        },
        0x7 => format!("ADD #{simm},R{n}"),
        0x8 => match n {
            0x0 => format!("MOV.B R0,@(${d:X},R{m})"),
            0x1 => format!("MOV.W R0,@(${:X},R{m})", d * 2),
            0x4 => format!("MOV.B @(${d:X},R{m}),R0"),
            0x5 => format!("MOV.W @(${:X},R{m}),R0", d * 2),
            0x8 => format!("CMP/EQ #{simm},R0"),
            0x9 => format!("BT ${near:08X}"),
            0xB => format!("BF ${near:08X}"),
            0xD => format!("BT/S ${near:08X}"),
            0xF => format!("BF/S ${near:08X}"),
            _ => undefined(),
        },
        0x9 => format!("MOV.W @(${:08X}),R{n}", after.wrapping_add(imm * 2)),
        0xA => format!("BRA ${far:08X}"),
        0xB => format!("BSR ${far:08X}"),
        0xC => match n {
            0x0..=0x2 => format!("MOV.{} R0,@(${:X},GBR)", size(n), imm << n),
            0x3 => format!("TRAPA #{imm}"),
            0x4..=0x6 => format!("MOV.{} @(${:X},GBR),R0", size(n - 4), imm << (n - 4)),
            0x7 => format!("MOVA @(${:08X}),R0", (after & !3).wrapping_add(imm * 4)),
            _ => {
                let name = ["TST", "AND", "XOR", "OR"][n as usize & 3];
                if n < 12 {
                    format!("{name} #${imm:02X},R0")
                } else {
                    format!("{name}.B #${imm:02X},@(R0,GBR)")
                }
            }
        },
        0xD => format!("MOV.L @(${:08X}),R{n}", (after & !3).wrapping_add(imm * 4)),
        0xE => format!("MOV #{simm},R{n}"),
        _ => undefined(),
    }
}

fn size(code: u16) -> &'static str {
    ["B", "W", "L", ""][code as usize & 3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonics() {
        for (op, text) in [
            (0x0009, "NOP"),
            (0x2FE6, "MOV.L R14,@-R15"),
            (0x6EF3, "MOV R15,R14"),
            (0x0124, "MOV.B R2,@(R0,R1)"),
            (0x51F3, "MOV.L @($C,R15),R1"),
            (0x89FE, "BT $06000000"),
            (0xAFFE, "BRA $06000000"),
            (0xD101, "MOV.L @($06000008),R1"),
            (0x3127, "CMP/GT R2,R1"),
            (0x4F22, "STS.L PR,@-R15"),
            (0x410B, "JSR @R1"),
            (0x2128, "TST R2,R1"),
            (0xC903, "AND #$03,R0"),
            (0xF000, ".WORD $F000"),
        ] {
            assert_eq!(mnemonic(op, 0x0600_0000), text);
        }
        for op in 0..=0xFFFF {
            mnemonic(op, 0xFFFF_FFFE);
        }
    }
}

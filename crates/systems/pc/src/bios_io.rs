//! Port I/O of HLE BIOS services, replayable as real IN/OUT instructions
//!
//! The BIOS services are implemented in Rust and normally program devices
//! directly. That is invisible to a virtual-8086 monitor (Windows 3.x
//! enhanced mode, Windows 95, EMM386): a monitor that traps ports through
//! the TSS I/O permission bitmap expects to see the BIOS's own IN/OUT
//! instructions. Windows' display driver (VDDVGA) for instance learns the
//! register values of a video mode by trapping the ports while the BIOS
//! sets that mode in a virtual machine.
//!
//! A service therefore records the port accesses it performs as a list of
//! [`IoOp`]s, together with display memory accesses that depend on the
//! register state it sets up (clearing memory after a mode set, loading
//! fonts into plane 2): a monitor may also virtualize display memory, so
//! those must go through the CPU's address space as well. When the caller runs in V86 mode and the bitmap traps any of
//! those ports, the emulator undoes the direct device changes and has the
//! CPU execute the same accesses instead: the list is encoded as a small
//! program on the caller's stack and [`RUNNER`] (x86 code in the BIOS ROM)
//! performs it with ordinary IN/OUT instructions before returning to the
//! caller with IRET. Large static data (mode tables, palettes) stays in ROM
//! and is referenced by block operations, so the stack use stays small.
//!
//! Stack layout built below the service's IRET frame (low to high):
//!
//! ```text
//! SS:SP = DS:SI -> program (encoded IoOps, terminated by kind 0)
//!                  saved ES, DI, DS, SI, DX, CX, BX, AX (runner restores)
//!                  IRET frame of the interrupt (IP, CS, FLAGS)
//! ```
//!
//! # References
//! - Intel 80386 Programmer's Reference Manual, 8.3 (I/O permission bitmap)
//!   and 15.2 (virtual-8086 mode I/O)

/// Offset of [`RUNNER`] in the BIOS ROM segment F000
pub const RUNNER_OFFSET: u16 = 0x1880;

/// Bytes the runner restores from the stack (ES DI DS SI DX CX BX AX)
pub const SAVED_REGS_SIZE: u16 = 16;

/// Executes an encoded program at SS:SP (DS:SI), then pops the saved
/// registers and IRETs. 8086 code only (the BIOS serves every CPU model),
/// except for accesses of 32 bits, which come with cards for a 386 or later.
/// Assembled (NASM, `bits 16`) from:
///
/// ```text
///         cld
/// next:   lodsb
///         test al, al
///         jnz have_op
///         jmp done
/// have_op:
///         mov cl, al
///         lodsw
///         mov dx, ax
///         cmp cl, 1
///         jne op_out16
///         lodsb
///         out dx, al
///         jmp next
/// op_out16:
///         cmp cl, 2
///         jne op_in8
///         lodsw
///         out dx, ax
///         jmp next
/// op_in8: cmp cl, 3
///         jne op_out32
///         in al, dx
///         jmp next
/// op_out32:
///         cmp cl, 8
///         jne op_fill
///         push eax
///         lodsd
///         out dx, eax
///         pop eax
///         jmp next
/// op_fill:
///         cmp cl, 6
///         jne op_copy
///         les di, [si]
///         mov cx, [si+4]
///         mov ax, [si+6]
///         rep stosw
///         add si, 8
///         jmp next
/// op_copy:
///         cmp cl, 7
///         jne op_block
///         les di, [si]
///         push ds
///         push si
///         mov bx, [si+12]
///         mov dx, [si+10]
///         mov ax, [si+8]
///         lds si, [si+4]
/// copy_row:
///         mov cx, ax
///         push di
///         rep movsb
///         pop di
///         add di, dx
///         dec bx
///         jnz copy_row
///         pop si
///         pop ds
///         add si, 14
///         jmp next
/// op_block:
///         mov ch, cl
///         lodsw
///         push ds
///         push si
///         mov bx, [si]
///         mov si, [si+2]
///         xchg si, bx
///         mov ds, ax
///         cmp ch, 4
///         jne blk_w
/// blk_b:  lodsb
///         out dx, al
///         dec bx
///         jnz blk_b
///         jmp blk_end
/// blk_w:  lodsw
///         out dx, ax
///         dec bx
///         jnz blk_w
/// blk_end:
///         pop si
///         pop ds
///         add si, 4
///         jmp next
/// done:   mov sp, si
///         pop es
///         pop di
///         pop ds
///         pop si
///         pop dx
///         pop cx
///         pop bx
///         pop ax
///         iret
/// ```
pub const RUNNER: &[u8] = &[
    0xFC, 0xAC, 0x84, 0xC0, 0x75, 0x03, 0xE9, 0x90, 0x00, 0x88, 0xC1, 0xAD, 0x89, 0xC2, 0x80, 0xF9,
    0x01, 0x75, 0x04, 0xAC, 0xEE, 0xEB, 0xEA, 0x80, 0xF9, 0x02, 0x75, 0x04, 0xAD, 0xEF, 0xEB, 0xE1,
    0x80, 0xF9, 0x03, 0x75, 0x03, 0xEC, 0xEB, 0xD9, 0x80, 0xF9, 0x08, 0x75, 0x0A, 0x66, 0x50, 0x66,
    0xAD, 0x66, 0xEF, 0x66, 0x58, 0xEB, 0xCA, 0x80, 0xF9, 0x06, 0x75, 0x0F, 0xC4, 0x3C, 0x8B, 0x4C,
    0x04, 0x8B, 0x44, 0x06, 0xF3, 0xAB, 0x83, 0xC6, 0x08, 0xEB, 0xB6, 0x80, 0xF9, 0x07, 0x75, 0x22,
    0xC4, 0x3C, 0x1E, 0x56, 0x8B, 0x5C, 0x0C, 0x8B, 0x54, 0x0A, 0x8B, 0x44, 0x08, 0xC5, 0x74, 0x04,
    0x89, 0xC1, 0x57, 0xF3, 0xA4, 0x5F, 0x01, 0xD7, 0x4B, 0x75, 0xF5, 0x5E, 0x1F, 0x83, 0xC6, 0x0E,
    0xEB, 0x8F, 0x88, 0xCD, 0xAD, 0x1E, 0x56, 0x8B, 0x1C, 0x8B, 0x74, 0x02, 0x87, 0xF3, 0x8E, 0xD8,
    0x80, 0xFD, 0x04, 0x75, 0x07, 0xAC, 0xEE, 0x4B, 0x75, 0xFB, 0xEB, 0x05, 0xAD, 0xEF, 0x4B, 0x75,
    0xFB, 0x5E, 0x1F, 0x83, 0xC6, 0x04, 0xE9, 0x68, 0xFF, 0x89, 0xF4, 0x07, 0x5F, 0x1F, 0x5E, 0x5A,
    0x59, 0x5B, 0x58, 0xCF,
];

/// One port or display memory access performed by a BIOS service
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum IoOp {
    /// OUT port, byte
    Out8(u16, u8),
    /// OUT port, word (low byte to `port`, high byte to `port + 1`)
    Out16(u16, u16),
    /// OUT port, double word. A driver may trap only the first port of a register.
    Out32(u16, u32),
    /// IN byte from port (for side effects, e.g. the VGA attribute
    /// flip-flop reset); the value is discarded
    In8(u16),
    /// OUT `count` bytes read from `seg:off`, one after another, to `port`
    OutBytes {
        port: u16,
        seg: u16,
        off: u16,
        count: u16,
    },
    /// OUT `count` words read from `seg:off` to `port`
    OutWords {
        port: u16,
        seg: u16,
        off: u16,
        count: u16,
    },
    /// Store `count` copies of the word `value` at `seg:off` (REP STOSW)
    Fill {
        seg: u16,
        off: u16,
        count: u16,
        value: u16,
    },
    /// Copy `rows` runs of `row_len` bytes from consecutive source bytes at
    /// `src_seg:src_off` to `dst_seg:dst_off`, the destination advancing by
    /// `dst_stride` per run (REP MOVSB per run; e.g. glyphs into the
    /// 32-byte character cells of VGA plane 2)
    Copy {
        src_seg: u16,
        src_off: u16,
        dst_seg: u16,
        dst_off: u16,
        row_len: u16,
        dst_stride: u16,
        rows: u16,
    },
}

impl IoOp {
    /// The same access with what it reads from the ROM of the built-in BIOS
    /// somewhere else: `place` turns an offset into a segment and an offset.
    pub fn with_rom_at(mut self, place: impl Fn(u16) -> (u16, u16)) -> Self {
        match &mut self {
            Self::OutBytes { seg, off, .. }
            | Self::OutWords { seg, off, .. }
            | Self::Copy {
                src_seg: seg,
                src_off: off,
                ..
            } if *seg == crate::vga_bios::ROM_SEGMENT => (*seg, *off) = place(*off),
            _ => {}
        }
        self
    }

    /// The same operation when the ports of the Voodoo3 are at `place`
    pub fn with_card_at(mut self, place: Option<u16>) -> Self {
        use emu_core::vga::avenger::BIOS_PORTS;
        let Some(place) = place else { return self };
        match &mut self {
            Self::Out32(port, _) if *port & 0xFF00 == BIOS_PORTS => *port = place | *port & 0xFF,
            // The scratch register with their address
            Self::Out16(0x3B4 | 0x3D4, value) if *value & 0xFF == 0x1C => {
                *value = place & 0xFF00 | 0x1C;
            }
            _ => {}
        }
        self
    }

    /// Port and access size of the port accesses this operation performs
    /// (blocks repeat one port); `None` for memory operations
    pub fn port_access(&self) -> Option<(u16, u32)> {
        match *self {
            IoOp::Out8(p, _) | IoOp::In8(p) | IoOp::OutBytes { port: p, .. } => Some((p, 1)),
            IoOp::Out16(p, _) | IoOp::OutWords { port: p, .. } => Some((p, 2)),
            IoOp::Out32(p, _) => Some((p, 4)),
            IoOp::Fill { .. } | IoOp::Copy { .. } => None,
        }
    }

    fn encode(&self, out: &mut Vec<u8>) {
        let mut put = |kind: u8, words: &[u16]| {
            out.push(kind);
            for w in words {
                out.extend_from_slice(&w.to_le_bytes());
            }
        };
        match *self {
            IoOp::Out8(p, v) => {
                put(1, &[p]);
                out.push(v);
            }
            IoOp::Out16(p, v) => put(2, &[p, v]),
            IoOp::Out32(p, v) => put(8, &[p, v as u16, (v >> 16) as u16]),
            IoOp::In8(p) => put(3, &[p]),
            IoOp::OutBytes {
                port,
                seg,
                off,
                count,
            } if count > 0 => put(4, &[port, seg, off, count]),
            IoOp::OutWords {
                port,
                seg,
                off,
                count,
            } if count > 0 => put(5, &[port, seg, off, count]),
            // The runner reads a (unused) port word after every kind
            IoOp::Fill {
                seg,
                off,
                count,
                value,
            } if count > 0 => put(6, &[0, off, seg, count, value]),
            IoOp::Copy {
                src_seg,
                src_off,
                dst_seg,
                dst_off,
                row_len,
                dst_stride,
                rows,
            } if row_len > 0 && rows > 0 => put(
                7,
                &[
                    0, dst_off, dst_seg, src_off, src_seg, row_len, dst_stride, rows,
                ],
            ),
            _ => {} // empty block
        }
    }
}

/// Encode `ops` as a runner program (with the terminating kind 0)
pub fn encode(ops: &[IoOp]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        op.encode(&mut out);
    }
    out.push(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_every_kind() {
        let prog = encode(&[
            IoOp::Out8(0x3C4, 0x02),
            IoOp::Out16(0x3D4, 0x0E0F),
            IoOp::In8(0x3DA),
            IoOp::Out32(0xD05C, 0x0104_0081),
            IoOp::OutBytes {
                port: 0x3C9,
                seg: 0xF000,
                off: 0xDA00,
                count: 192,
            },
            IoOp::OutWords {
                port: 0x3CE,
                seg: 0xF000,
                off: 0xD000,
                count: 0,
            },
            IoOp::Fill {
                seg: 0xB800,
                off: 0x10,
                count: 2,
                value: 0x0720,
            },
            IoOp::Copy {
                src_seg: 0xF000,
                src_off: 0xA000,
                dst_seg: 0xA000,
                dst_off: 0,
                row_len: 16,
                dst_stride: 32,
                rows: 256,
            },
        ]);
        assert_eq!(
            prog,
            vec![
                1, 0xC4, 0x03, 0x02, //
                2, 0xD4, 0x03, 0x0F, 0x0E, //
                3, 0xDA, 0x03, //
                8, 0x5C, 0xD0, 0x81, 0x00, 0x04, 0x01, //
                4, 0xC9, 0x03, 0x00, 0xF0, 0x00, 0xDA, 192, 0, //
                6, 0, 0, 0x10, 0, 0x00, 0xB8, 2, 0, 0x20, 0x07, //
                7, 0, 0, 0, 0, 0x00, 0xA0, 0x00, 0xA0, 0x00, 0xF0, 16, 0, 32, 0, 0, 1, //
                0
            ]
        );
    }
}

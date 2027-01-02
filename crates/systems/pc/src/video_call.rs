//! INT 10h for programs that run the ROM of the video adapter themselves.
//!
//! The kernel of Windows Vista and later does not go to virtual-8086 mode for the
//! video BIOS. It reads the instructions and does what they say, in protected mode.
//! Our ROM has a trap in place of the functions, and such an interpreter knows
//! nothing of it. So the entry first asks, at the management ports of the chipset,
//! whether the processor is in protected mode. Then only an interpreter can be at
//! work, and the rest of the ROM hands over the registers and the caller's buffer
//! byte by byte, in instructions of the 8086. Windows also has a memory of its own
//! for the interpreter, which the functions could not reach.
//!
//! # Ports
//! B3h takes and gives bytes, B2h takes the commands:
//! - [`ASK`]: B3h gives [`INTERPRETER`] if the long way is needed.
//! - [`FIND_BUFFER`], after the registers (AX, BX, CX, DX, SI, DI, BP, DS, ES): B3h
//!   gives how many bytes of ES the function reads, and where they are.
//! - [`CALL`], after these bytes: B3h gives how many bytes the function has written
//!   and where they go in ES, the bytes and the registers.
//!
//! # References
//! - Ralf Brown's Interrupt List (INT 10h): the buffers of the functions
//! - VESA BIOS Extension (VBE) Core Functions 2.0

use crate::cpu::PcCpu;
use std::collections::VecDeque;

pub const ASK: u8 = 0xD6;
pub const FIND_BUFFER: u8 = 0xD7;
pub const CALL: u8 = 0xD8;
const INTERPRETER: u8 = 0x5A;

/// Registers that go over
const REGISTERS: usize = 9;
/// No function has a larger buffer.
const MAX_BYTES: usize = 0x2000;
/// Where the buffer is while a function runs; the memory gets its bytes back.
const SCRATCH_SEGMENT: u16 = 0x7000;

/// The entry of INT 10h in the ROM, which goes on with the far jump to `service`
/// unless an interpreter runs it. Assembled (GNU as) from:
///
/// ```text
///         push ax
///         xor al, al
///         out 0B3h, al
///         mov al, 0D6h            ; ASK
///         out 0B2h, al
///         in al, 0B3h
///         cmp al, 5Ah
///         pop ax
///         je slow
///         jmp F000h:service
/// slow:   push es, ds, bp, di, si, dx, cx, bx, ax
///         cld
///         push ss
///         pop ds
///         mov si, sp
///         mov cx, 18
/// send:   lodsb
///         out 0B3h, al
///         loop send
///         mov al, 0D7h            ; FIND_BUFFER
///         out 0B2h, al
///         in al, 0B3h -> cl, ch, dl, dh
///         push es
///         pop ds
///         mov si, dx
///         jcxz call
/// input:  lodsb
///         out 0B3h, al
///         loop input
/// call:   mov al, 0D8h            ; CALL
///         out 0B2h, al
///         in al, 0B3h -> cl, ch, dl, dh
///         mov di, dx
///         jcxz done
/// output: in al, 0B3h
///         stosb
///         loop output
/// done:   push ss
///         pop es
///         mov di, sp
///         mov cx, 18
/// get:    in al, 0B3h
///         stosb
///         loop get
///         pop ax, bx, cx, dx, si, di, bp, ds, es
///         iret
/// ```
pub fn entry(service: u16) -> Vec<u8> {
    let [low, high] = service.to_le_bytes();
    let mut code = vec![
        0x50, 0x30, 0xC0, 0xE6, 0xB3, 0xB0, 0xD6, 0xE6, 0xB2, 0xE4, 0xB3, 0x3C, 0x5A, 0x58, 0x74,
        0x05,
    ];
    code.extend([0xEA, low, high, 0x00, 0xF0]);
    code.extend_from_slice(SLOW);
    code
}

#[rustfmt::skip]
const SLOW: &[u8] = &[
    0x06, 0x1E, 0x55, 0x57, 0x56, 0x52, 0x51, 0x53, 0x50, 0xFC, 0x16, 0x1F,
    0x89, 0xE6, 0xB9, 0x12, 0x00, 0xAC, 0xE6, 0xB3, 0xE2, 0xFB, 0xB0, 0xD7,
    0xE6, 0xB2, 0xE4, 0xB3, 0x88, 0xC1, 0xE4, 0xB3, 0x88, 0xC5, 0xE4, 0xB3,
    0x88, 0xC2, 0xE4, 0xB3, 0x88, 0xC6, 0x06, 0x1F, 0x89, 0xD6, 0xE3, 0x05,
    0xAC, 0xE6, 0xB3, 0xE2, 0xFB, 0xB0, 0xD8, 0xE6, 0xB2, 0xE4, 0xB3, 0x88,
    0xC1, 0xE4, 0xB3, 0x88, 0xC5, 0xE4, 0xB3, 0x88, 0xC2, 0xE4, 0xB3, 0x88,
    0xC6, 0x89, 0xD7, 0xE3, 0x05, 0xE4, 0xB3, 0xAA, 0xE2, 0xFB, 0x16, 0x07,
    0x89, 0xE7, 0xB9, 0x12, 0x00, 0xE4, 0xB3, 0xAA, 0xE2, 0xFB, 0x58, 0x5B,
    0x59, 0x5A, 0x5E, 0x5F, 0x5D, 0x1F, 0x07, 0xCF,
];

/// The call that is under way
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct VideoCall {
    from_rom: Vec<u8>,
    to_rom: VecDeque<u8>,
    registers: [u16; REGISTERS],
}

impl VideoCall {
    /// A byte went to port B3h.
    pub fn write(&mut self, byte: u8) {
        if self.from_rom.len() < MAX_BYTES {
            self.from_rom.push(byte);
        }
    }

    /// The next byte for port B3h
    pub fn read(&mut self) -> Option<u8> {
        self.to_rom.pop_front()
    }

    fn answer(&mut self, words: &[u16]) {
        self.to_rom
            .extend(words.iter().flat_map(|w| w.to_le_bytes()));
    }
}

/// The part of ES that a function uses
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Buffer {
    at: u16,
    reads: u16,
    writes: u16,
}

impl Buffer {
    fn of([ax, bx, cx, dx, _, di, bp, ..]: [u16; REGISTERS]) -> Self {
        let [al, ah] = ax.to_le_bytes();
        let bl = bx as u8;
        let (at, reads, writes) = match (ah, al) {
            (0x10, 0x02) => (dx, 17, 0),
            (0x10, 0x09) => (dx, 0, 17),
            (0x10, 0x12) => (dx, cx.min(256) * 3, 0),
            (0x10, 0x17) => (dx, 0, cx.min(256) * 3),
            (0x11, 0x00 | 0x10) => (bp, cx.min(256) * (bx >> 8).min(32), 0),
            (0x13, _) => (bp, cx.min(0x400) << (al >> 1 & 1), 0),
            (0x1B, _) => (di, 0, 64),
            // The first four bytes ask for the long form.
            (0x4F, 0x00) => (di, 4, 512),
            (0x4F, 0x01) => (di, 0, 256),
            (0x4F, 0x09) if bl == 1 => (di, 0, cx.min(256) * 4),
            (0x4F, 0x09) => (di, cx.min(256) * 4, 0),
            (0x4F, 0x15) if bl == 1 => (di, 0, 128),
            _ => (0, 0, 0),
        };
        Self { at, reads, writes }
    }
}

impl PcCpu {
    /// Do a command of the ROM. Returns false for other commands.
    pub(crate) fn video_rom_command(&mut self, command: u8) -> bool {
        match command {
            ASK => {
                let is_interpreter = self.cpu.in_protected_mode() && !self.cpu.in_v86_mode();
                let bus = &mut self.cpu.memory;
                if is_interpreter {
                    bus.io_write(0xB3, INTERPRETER);
                }
                bus.video_call = is_interpreter.then(VideoCall::default);
            }
            FIND_BUFFER => self.find_video_buffer(),
            CALL => self.call_video_function(),
            _ => return false,
        }
        true
    }

    fn find_video_buffer(&mut self) {
        let Some(call) = &mut self.cpu.memory.video_call else {
            return;
        };
        let bytes = std::mem::take(&mut call.from_rom);
        for (register, pair) in call.registers.iter_mut().zip(bytes.as_chunks().0) {
            *register = u16::from_le_bytes(*pair);
        }
        let buffer = Buffer::of(call.registers);
        call.answer(&[buffer.reads, buffer.at]);
    }

    fn call_video_function(&mut self) {
        let Some(mut call) = self.cpu.memory.video_call.take() else {
            return;
        };
        let buffer = Buffer::of(call.registers);
        let scratch = (SCRATCH_SEGMENT as u32) << 4;
        let size = buffer.reads.max(buffer.writes) as u32;
        // The functions stay in the segment, whatever the caller's offset is.
        let memory: Vec<u8> = (scratch..scratch + size)
            .map(|a| self.mem_read(a))
            .collect();
        for (address, i) in (scratch..scratch + size).zip(0..) {
            self.mem_write(address, call.from_rom.get(i).copied().unwrap_or(0));
        }

        let cpu = &self.cpu;
        let outside = (
            [
                cpu.ax, cpu.bx, cpu.cx, cpu.dx, cpu.si, cpu.di, cpu.bp, cpu.flags,
            ],
            [cpu.ds, cpu.es],
        );
        let [ax, bx, cx, dx, si, di, bp, ds, es] = call.registers;
        let has_buffer = size > 0;
        let place = |offset: u16| {
            if has_buffer && offset == buffer.at {
                0
            } else {
                offset
            }
        };
        // Only the register of the buffer points into it.
        let (mut new_dx, mut new_di, mut new_bp) = (dx, di, bp);
        match ax >> 8 {
            0x10 => new_dx = place(dx),
            0x11 | 0x13 => new_bp = place(bp),
            _ => new_di = place(di),
        }
        let new_es = if has_buffer { SCRATCH_SEGMENT } else { es };
        let cpu = &mut self.cpu;
        [cpu.ax, cpu.bx, cpu.cx, cpu.dx] = [ax, bx, cx, new_dx].map(u32::from);
        [cpu.si, cpu.di, cpu.bp] = [si, new_di, new_bp].map(u32::from);
        [cpu.ds, cpu.es] = [ds, new_es];
        self.vga_int10h();

        let cpu = &mut self.cpu;
        let back = |now: u32, given: u16, real: u16| {
            if now as u16 == given {
                real
            } else {
                now as u16
            }
        };
        let registers = [
            cpu.ax as u16,
            cpu.bx as u16,
            cpu.cx as u16,
            back(cpu.dx, new_dx, dx),
            cpu.si as u16,
            back(cpu.di, new_di, di),
            back(cpu.bp, new_bp, bp),
            cpu.ds,
            if cpu.es == new_es { es } else { cpu.es },
        ];
        let general;
        (general, [cpu.ds, cpu.es]) = outside;
        [
            cpu.ax, cpu.bx, cpu.cx, cpu.dx, cpu.si, cpu.di, cpu.bp, cpu.flags,
        ] = general;

        // A short answer leaves the rest of the caller's buffer alone.
        let asked_long = call.from_rom == *b"VBE2";
        let writes = match ax {
            0x4F00 if !asked_long => 256,
            _ => buffer.writes,
        };
        let is_done = ax >> 8 != 0x4F || registers[0] == 0x004F;
        let writes = if is_done { writes } else { 0 };
        call.answer(&[writes, buffer.at]);
        for address in scratch..scratch + writes as u32 {
            let byte = self.mem_read(address);
            call.to_rom.push_back(byte);
        }
        call.answer(&registers);
        for (address, byte) in (scratch..).zip(memory) {
            self.mem_write(address, byte);
        }
        call.from_rom.clear();
        self.cpu.memory.video_call = Some(call);
    }
}

#[cfg(test)]
mod tests;

//! The BIOS functions for a PS/2 mouse: INT 15h AH=C2h and IRQ 12
//!
//! A driver gives the address of its handler and turns the mouse on. The interrupt
//! handler in the ROM collects the bytes of a packet in the extended BIOS data
//! area, and calls the driver with the packet on the stack.
//!
//! References: IBM PS/2 and PC BIOS Interface Technical Reference, "Pointing
//! Device BIOS Interface" (INT 15h) and the extended BIOS data area; Ralf Brown's
//! Interrupt List, INT 15h AH=C2h.

use crate::bios::HLE_TRAP_OPCODE;
use crate::cpu::PcCpu;

pub const IRQ12_HANDLER: u16 = 0x9100;
pub const TRAP_MOUSE_IRQ: u8 = 0x74;

/// Offsets in the extended BIOS data area: the handler of the driver, the bytes
/// that have come of a packet, the size of a packet less 1 with
/// [`HAS_HANDLER`], and the packet
const HANDLER: u16 = 0x22;
const RECEIVED: u16 = 0x26;
const PACKET_SIZE: u16 = 0x27;
const PACKET: u16 = 0x28;
const HAS_HANDLER: u8 = 0x80;

const BAD_FUNCTION: u8 = 0x01;
const BAD_VALUE: u8 = 0x02;
const NO_ANSWER: u8 = 0x03;
const NO_HANDLER: u8 = 0x05;

/// Command byte of the keyboard controller: translation, and interrupts of the
/// keyboard and the mouse
const WITH_MOUSE: u8 = 0x47;

#[rustfmt::skip]
const HANDLER_CODE: &[u8] = &[
    0xFC, // CLD
    0x60, // PUSHA
    0x1E, // PUSH DS
    0x06, // PUSH ES
    0xE4, 0x60, // IN AL,60h
    // Gives the packet in AX, BX and CX, the data area in BP, and in DX whether to
    // call the driver
    HLE_TRAP_OPCODE, TRAP_MOUSE_IRQ,
    0x85, 0xD2, // TEST DX,DX
    0x74, 0x0E, // JZ end
    0x8E, 0xDD, // MOV DS,BP
    0x50, // PUSH AX
    0x53, // PUSH BX
    0x51, // PUSH CX
    0x6A, 0x00, // PUSH 0
    0xFF, 0x1E, HANDLER as u8, 0x00, // CALL FAR [HANDLER]
    0x83, 0xC4, 0x08, // ADD SP,8
    0xB0, 0x20, // end: MOV AL,20h
    0xE6, 0xA0, // OUT A0h,AL
    0xE6, 0x20, // OUT 20h,AL
    0x07, // POP ES
    0x1F, // POP DS
    0x61, // POPA
    0xCF, // IRET
];

pub fn is_irq_handler(ip: u16) -> bool {
    (IRQ12_HANDLER..IRQ12_HANDLER + HANDLER_CODE.len() as u16).contains(&ip)
}

/// Add the interrupt handler to the ROM
pub fn write(bios: &mut [u8]) {
    let at = IRQ12_HANDLER as usize;
    bios[at..at + HANDLER_CODE.len()].copy_from_slice(HANDLER_CODE);
}

impl PcCpu {
    fn mouse_data(&self, offset: u16) -> u32 {
        ((self.ebda_segment() as u32) << 4) + offset as u32
    }

    /// Bit 2 of the equipment word
    pub(crate) fn pointing_device_flag(&self) -> u16 {
        (self.cpu.memory.kbc.has_aux() as u16) << 2
    }

    /// The self-test finds the mouse.
    pub(crate) fn start_mouse(&mut self) {
        let kbc = &mut self.cpu.memory.kbc;
        if kbc.has_aux() {
            kbc.write_command(0x60);
            kbc.write_data(WITH_MOUSE);
            // Let IRQ 12 through
            let pic = &mut self.cpu.memory.pic;
            let mask = pic.io_read(0xA1);
            pic.io_write(0xA1, mask & !0x10);
        }
    }

    /// Send a command to the mouse, and get what it answers after its
    /// acknowledgment
    fn mouse_command(&mut self, bytes: &[u8]) -> Result<Vec<u8>, u8> {
        const ACKNOWLEDGE: u8 = 0xFA;
        let mouse = self.cpu.memory.kbc.aux_mut().ok_or(NO_ANSWER)?;
        let mut answer = Vec::new();
        for byte in bytes {
            mouse.write(*byte);
            answer = std::iter::from_fn(|| mouse.read()).collect();
            if answer.first() != Some(&ACKNOWLEDGE) {
                return Err(NO_ANSWER);
            }
        }
        Ok(answer.split_off(1))
    }

    /// AL = function. The carry flag tells whether it failed, with the reason in AH.
    pub(crate) fn mouse_bios(&mut self) -> u32 {
        let result = self.mouse_function();
        let status = result.err().unwrap_or(0);
        self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | (status as u32) << 8;
        self.set_carry_flag(result.is_err());
        51
    }

    fn mouse_function(&mut self) -> Result<(), u8> {
        const RATES: [u8; 7] = [10, 20, 40, 60, 80, 100, 200];
        let [_, value, ..] = self.cpu.bx.to_le_bytes();
        let size = self.mem_read(self.mouse_data(PACKET_SIZE));
        let set = |register: &mut u32, low: u8| *register = *register & !0xFF | low as u32;
        match self.cpu.ax as u8 {
            0x00 => match value {
                0 => drop(self.mouse_command(&[0xF5])?),
                1 if size & HAS_HANDLER == 0 => return Err(NO_HANDLER),
                1 => {
                    self.start_mouse();
                    self.mem_write(self.mouse_data(RECEIVED), 0);
                    self.mouse_command(&[0xF4])?;
                }
                _ => return Err(BAD_VALUE),
            },
            function @ (0x01 | 0x05) => {
                if function == 0x05 {
                    if !(1..=8).contains(&value) {
                        return Err(BAD_VALUE);
                    }
                    let size = size & HAS_HANDLER | (value - 1);
                    self.mem_write(self.mouse_data(PACKET_SIZE), size);
                }
                self.mem_write(self.mouse_data(RECEIVED), 0);
                let answer = self.mouse_command(&[0xFF])?;
                let [test, id] = answer[..] else {
                    return Err(NO_ANSWER);
                };
                self.cpu.bx = self.cpu.bx & 0xFFFF_0000 | u16::from_le_bytes([test, id]) as u32;
            }
            0x02 => {
                let rate = *RATES.get(value as usize).ok_or(BAD_VALUE)?;
                self.mouse_command(&[0xF3, rate])?;
            }
            0x03 if value > 3 => return Err(BAD_VALUE),
            0x03 => drop(self.mouse_command(&[0xE8, value])?),
            0x04 => {
                let id = self.mouse_command(&[0xF2])?[0];
                self.cpu.bx = self.cpu.bx & 0xFFFF_00FF | (id as u32) << 8;
            }
            0x06 => match value {
                0 => {
                    let status = self.mouse_command(&[0xE9])?;
                    set(&mut self.cpu.bx, status[0]);
                    set(&mut self.cpu.cx, status[1]);
                    set(&mut self.cpu.dx, status[2]);
                }
                1 | 2 => drop(self.mouse_command(&[0xE5 + value])?),
                _ => return Err(BAD_VALUE),
            },
            0x07 => {
                let (offset, segment) = (self.cpu.bx as u16, self.cpu.es);
                let handler = offset
                    .to_le_bytes()
                    .into_iter()
                    .chain(segment.to_le_bytes());
                for (address, byte) in (self.mouse_data(HANDLER)..).zip(handler) {
                    self.mem_write(address, byte);
                }
                let has_handler = (offset, segment) != (0, 0);
                let flag = if has_handler { HAS_HANDLER } else { 0 };
                self.mem_write(self.mouse_data(PACKET_SIZE), size & !HAS_HANDLER | flag);
            }
            _ => return Err(BAD_FUNCTION),
        }
        Ok(())
    }

    /// A byte from the mouse, in AL
    pub(crate) fn bios_mouse_irq(&mut self) {
        let byte = self.cpu.ax as u8;
        let flags = self.mem_read(self.mouse_data(PACKET_SIZE));
        let received = self.mem_read(self.mouse_data(RECEIVED)) & 7;
        self.mem_write(self.mouse_data(PACKET + received as u16), byte);
        let is_whole = received >= flags & 7;
        let next = if is_whole { 0 } else { received + 1 };
        self.mem_write(self.mouse_data(RECEIVED), next);

        let segment = self.ebda_segment();
        let packet = |i| self.mem_read(self.mouse_data(PACKET + i)) as u32;
        let (status, x, y) = (packet(0), packet(1), packet(2));
        let calls = is_whole && flags & HAS_HANDLER != 0;
        let word = |register: &mut u32, value| *register = *register & 0xFFFF_0000 | value;
        word(&mut self.cpu.ax, status);
        word(&mut self.cpu.bx, x);
        word(&mut self.cpu.cx, y);
        word(&mut self.cpu.dx, calls as u32);
        word(&mut self.cpu.bp, segment as u32);
    }
}

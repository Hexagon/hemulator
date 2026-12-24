//! DSP of the SCU: a fixed-point processor for matrix and vector work
//!
//! Runs at half the clock of the SH-2s. DMA is done at once: [`ScuDsp::run`]
//! stops for it, and the caller moves the data.

use emu_core::serde_state::{big_array, big_array2};
use serde::{Deserialize, Serialize};

const MASK_48: u64 = 0xFFFF_FFFF_FFFF;

/// Bits of the control port
mod control {
    pub const END: u32 = 1 << 18;
    pub const EXECUTE: u32 = 1 << 16;
    pub const LOAD_PC: u32 = 1 << 15;
}

/// A transfer between the data memory and the buses
pub struct Transfer {
    pub address: u32,
    pub from_bus: bool,
    /// Code for the address step
    pub step: u32,
    pub count: u32,
    /// Bank of the data memory, or 4 for the program memory
    bank: u32,
    /// The address register keeps its value
    hold: bool,
}

pub enum Stop {
    /// The time is over, or the program has ended
    Idle,
    Transfer(Transfer),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ScuDsp {
    #[serde(with = "big_array")]
    program: [u32; 256],
    #[serde(with = "big_array2")]
    data: [[u32; 64]; 4],
    pc: u8,
    /// Instruction after a jump, which is still executed
    delay: Option<u8>,
    counters: [u8; 4],
    ra0: u32,
    wa0: u32,
    lop: u16,
    top: u8,
    rx: i32,
    ry: i32,
    /// Registers with 48 bits
    p: u64,
    ac: u64,
    alu: u64,
    sign: bool,
    zero: bool,
    carry: bool,
    overflow: bool,
    pub running: bool,
    end: bool,
    /// The program has ended with an interrupt
    pub interrupt: bool,
    /// Address for the data port
    port: u8,
    /// Instructions to run. Negative after long transfers.
    budget: i64,
}

fn extend(val: u32) -> u64 {
    val as i32 as i64 as u64 & MASK_48
}

impl ScuDsp {
    pub fn new() -> Self {
        Self {
            program: [0; 256],
            data: [[0; 64]; 4],
            pc: 0,
            delay: None,
            counters: [0; 4],
            ra0: 0,
            wa0: 0,
            lop: 0,
            top: 0,
            rx: 0,
            ry: 0,
            p: 0,
            ac: 0,
            alu: 0,
            sign: false,
            zero: false,
            carry: false,
            overflow: false,
            running: false,
            end: false,
            interrupt: false,
            port: 0,
            budget: 0,
        }
    }

    // --- Ports ---

    pub fn read_control(&mut self) -> u32 {
        let flag = |val: bool, bit: u32| (val as u32) << bit;
        let val = self.pc as u32
            | flag(self.running, 16)
            | if self.end { control::END } else { 0 }
            | flag(self.overflow, 19)
            | flag(self.carry, 20)
            | flag(self.zero, 21)
            | flag(self.sign, 22);
        self.end = false;
        self.overflow = false;
        val
    }

    pub fn write_control(&mut self, val: u32) {
        if val & control::LOAD_PC != 0 {
            self.pc = val as u8;
            self.delay = None;
        }
        let start = val & control::EXECUTE != 0;
        if start && !self.running {
            self.budget = 0;
        }
        self.running = start;
    }

    pub fn write_program(&mut self, val: u32) {
        self.program[self.pc as usize] = val;
        self.pc = self.pc.wrapping_add(1);
    }

    pub fn write_address(&mut self, val: u32) {
        self.port = val as u8;
    }

    pub fn read_data(&mut self) -> u32 {
        let val = self.data[self.port as usize >> 6][self.port as usize & 63];
        self.port = self.port.wrapping_add(1);
        val
    }

    pub fn write_data(&mut self, val: u32) {
        self.data[self.port as usize >> 6][self.port as usize & 63] = val;
        self.port = self.port.wrapping_add(1);
    }

    // --- Transfers ---

    /// Take a long from the bus, number `index` of a transfer.
    pub fn store(&mut self, transfer: &Transfer, index: u32, val: u32) {
        if let Some(counter) = self.counters.get_mut(transfer.bank as usize) {
            self.data[transfer.bank as usize][*counter as usize] = val;
            *counter = (*counter + 1) & 63;
        } else {
            self.program[index as usize & 0xFF] = val;
        }
    }

    /// Give a long to the bus.
    pub fn load(&mut self, transfer: &Transfer) -> u32 {
        self.read_source(transfer.bank & 3 | 4)
    }

    /// The transfer has ended at this address.
    pub fn finish(&mut self, transfer: &Transfer, address: u32) {
        self.budget -= transfer.count as i64;
        if !transfer.hold {
            if transfer.from_bus {
                self.ra0 = address >> 2;
            } else {
                self.wa0 = address >> 2;
            }
        }
    }

    // --- Program ---

    /// Give the program time.
    pub fn add_time(&mut self, instructions: u32) {
        self.budget = (self.budget + instructions as i64).min(0x1_0000);
    }

    /// Run until the time is over, or a transfer is needed.
    pub fn run(&mut self) -> Stop {
        while self.running && self.budget > 0 {
            self.budget -= 1;
            let pc = self.delay.take().unwrap_or_else(|| {
                let pc = self.pc;
                self.pc = pc.wrapping_add(1);
                pc
            });
            let op = self.program[pc as usize];
            match op >> 28 {
                0..=3 => self.operate(op),
                8..=11 => self.load_immediate(op),
                12 => return Stop::Transfer(self.prepare_transfer(op)),
                13 => {
                    if op & 0x3F8_0000 == 0 || self.condition(op >> 19) {
                        self.jump(op as u8);
                    }
                }
                14 => {
                    if self.lop != 0 {
                        self.lop = self.lop.wrapping_sub(1) & 0xFFF;
                        // LPS repeats the next instruction, BTM jumps to TOP
                        let target = if op & 0x800_0000 != 0 {
                            self.pc
                        } else {
                            self.top
                        };
                        if op & 0x800_0000 != 0 {
                            // It is executed LOP + 1 times
                            self.repeat(target);
                        } else {
                            self.jump(target);
                        }
                    }
                }
                15 => {
                    self.running = false;
                    if op & 0x800_0000 != 0 {
                        self.end = true;
                        self.interrupt = true;
                    }
                }
                _ => {}
            }
        }
        Stop::Idle
    }

    fn jump(&mut self, target: u8) {
        self.delay = Some(self.pc);
        self.pc = target;
    }

    /// LPS: run the instruction now, and go back to the LPS.
    fn repeat(&mut self, next: u8) {
        self.delay = Some(next);
        self.pc = next.wrapping_sub(1);
    }

    fn condition(&self, code: u32) -> bool {
        // T0, a transfer is active, is never seen
        let met =
            code & 1 != 0 && self.zero || code & 2 != 0 && self.sign || code & 4 != 0 && self.carry;
        met == (code & 0x20 != 0)
    }

    /// Read the data memory: codes 0 to 3, and 4 to 7 to go to the next address
    fn read_source(&mut self, code: u32) -> u32 {
        let bank = code as usize & 3;
        let val = self.data[bank][self.counters[bank] as usize];
        if code & 4 != 0 {
            self.counters[bank] = (self.counters[bank] + 1) & 63;
        }
        val
    }

    fn write_destination(&mut self, code: u32, val: u32) {
        match code {
            0..=3 => {
                let counter = &mut self.counters[code as usize];
                self.data[code as usize][*counter as usize] = val;
                *counter = (*counter + 1) & 63;
            }
            4 => self.rx = val as i32,
            5 => self.p = extend(val),
            6 => self.ra0 = val & 0x1FF_FFFF,
            7 => self.wa0 = val & 0x1FF_FFFF,
            10 => self.lop = val as u16 & 0xFFF,
            11 => self.top = val as u8,
            12..=15 => self.counters[code as usize & 3] = val as u8 & 63,
            _ => {}
        }
    }

    fn operate(&mut self, op: u32) {
        self.calculate(op >> 26 & 15);

        // Both buses see the counters from before, which go on only once
        let counters = self.counters;
        let mut used = [false; 4];
        let mut read = |dsp: &Self, code: u32| {
            let bank = code as usize & 3;
            used[bank] |= code & 4 != 0;
            dsp.data[bank][counters[bank] as usize]
        };
        let product = (self.rx as i64 * self.ry as i64) as u64 & MASK_48;
        // X bus
        let source = op >> 20 & 7;
        match op >> 23 & 3 {
            2 => self.p = product,
            3 => self.p = extend(read(self, source)),
            _ => {}
        }
        if op & 0x200_0000 != 0 {
            self.rx = read(self, source) as i32;
        }
        // Y bus
        let source = op >> 14 & 7;
        match op >> 17 & 3 {
            1 => self.ac = 0,
            2 => self.ac = self.alu,
            3 => self.ac = extend(read(self, source)),
            _ => {}
        }
        if op & 0x8_0000 != 0 {
            self.ry = read(self, source) as i32;
        }
        // D1 bus
        let write = match op >> 12 & 3 {
            1 => Some(op as i8 as u32),
            3 => Some(match op & 15 {
                source @ 0..=7 => read(self, source),
                9 => self.alu as u32,
                10 => (self.alu >> 16) as u32,
                _ => u32::MAX,
            }),
            _ => None,
        };
        for (counter, used) in self.counters.iter_mut().zip(used) {
            if used {
                *counter = (*counter + 1) & 63;
            }
        }
        if let Some(val) = write {
            let target = op >> 8 & 15;
            if target < 4 {
                // Written to the address from before
                let bank = target as usize;
                self.data[bank][counters[bank] as usize] = val;
                self.counters[bank] = (counters[bank] + 1) & 63;
            } else {
                self.write_destination(target, val);
            }
        }
    }

    fn calculate(&mut self, code: u32) {
        let (a, p) = (self.ac as u32, self.p as u32);
        let result = match code {
            1..=3 => {
                self.carry = false;
                match code {
                    1 => a & p,
                    2 => a | p,
                    _ => a ^ p,
                }
            }
            4 => {
                let (sum, carry) = a.overflowing_add(p);
                self.carry = carry;
                self.overflow |= !(a ^ p) & (a ^ sum) & 0x8000_0000 != 0;
                sum
            }
            5 => {
                let (difference, borrow) = a.overflowing_sub(p);
                self.carry = borrow;
                self.overflow |= (a ^ p) & (a ^ difference) & 0x8000_0000 != 0;
                difference
            }
            6 => {
                // All 48 bits
                let sum = self.ac + self.p;
                self.carry = sum >> 48 != 0;
                self.overflow |= !(self.ac ^ self.p) & (self.ac ^ sum) & (1 << 47) != 0;
                self.alu = sum & MASK_48;
                self.zero = self.alu == 0;
                self.sign = self.alu >> 47 != 0;
                return;
            }
            8 => {
                self.carry = a & 1 != 0;
                (a as i32 >> 1) as u32
            }
            9 => {
                self.carry = a & 1 != 0;
                a.rotate_right(1)
            }
            10 => {
                self.carry = a >> 31 != 0;
                a << 1
            }
            11 => {
                self.carry = a >> 31 != 0;
                a.rotate_left(1)
            }
            15 => {
                self.carry = a >> 24 & 1 != 0;
                a.rotate_left(8)
            }
            _ => {
                // The accumulator passes through
                self.alu = self.ac;
                return;
            }
        };
        self.alu = self.ac & (0xFFFF << 32) | result as u64;
        self.zero = result == 0;
        self.sign = result >> 31 != 0;
    }

    fn load_immediate(&mut self, op: u32) {
        let target = op >> 26 & 15;
        let val = if op & 0x200_0000 != 0 {
            if !self.condition(op >> 19) {
                return;
            }
            (op << 13) as i32 >> 13
        } else {
            (op << 7) as i32 >> 7
        } as u32;
        if target == 12 {
            // Subroutine call: the return address goes to TOP
            self.top = self.pc;
            self.jump(val as u8);
        } else if target < 8 || target == 10 {
            self.write_destination(target, val);
        }
    }

    fn prepare_transfer(&mut self, op: u32) -> Transfer {
        let from_bus = op & 0x1000 == 0;
        let count = if op & 0x2000 != 0 {
            self.read_source(op & 7)
        } else {
            op
        };
        let count = match count & 0xFF {
            0 => 256,
            count => count,
        };
        Transfer {
            address: if from_bus { self.ra0 } else { self.wa0 } << 2,
            from_bus,
            step: op >> 15 & 7,
            count,
            bank: op >> 8 & 7,
            hold: op & 0x4000 != 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(program: &[u32], data: &[(u8, u32)]) -> ScuDsp {
        let mut dsp = ScuDsp::new();
        dsp.write_control(control::LOAD_PC);
        program.iter().for_each(|&op| dsp.write_program(op));
        for &(address, val) in data {
            dsp.write_address(address as u32);
            dsp.write_data(val);
        }
        dsp.write_control(control::LOAD_PC | control::EXECUTE);
        dsp.add_time(1000);
        assert!(matches!(dsp.run(), Stop::Idle));
        assert!(!dsp.running);
        dsp
    }

    #[test]
    fn multiplies_and_adds() {
        let mut dsp = run(
            &[
                // MOV MC0,X  MOV MC1,Y  CLR A
                1 << 25 | 4 << 20 | 1 << 19 | 1 << 17 | 5 << 14,
                // MOV MUL,P  MOV MC0,X  MOV MC1,Y
                2 << 23 | 1 << 25 | 4 << 20 | 1 << 19 | 5 << 14,
                // AD2  MOV ALU,A  MOV MUL,P
                6 << 26 | 2 << 23 | 2 << 17,
                // AD2  MOV ALL,MC2
                6 << 26 | 3 << 12 | 2 << 8 | 9,
                0xF800_0000,
            ],
            &[(0, 3), (1, -7i32 as u32), (0x40, 5), (0x41, 4)],
        );
        dsp.write_address(0x80);
        assert_eq!(dsp.read_data() as i32, 3 * 5 - 7 * 4);
        assert!(dsp.interrupt);
        let val = dsp.read_control();
        assert_eq!(val & (control::END | 1 << 22), control::END | 1 << 22);
        assert_eq!(dsp.read_control() & control::END, 0);
    }

    #[test]
    fn loops_and_jumps() {
        let mut dsp = run(
            &[
                0x8000_0000 | 10 << 26 | 3, // MVI 3,LOP
                0xE800_0000,                // LPS
                1 << 12 | 0x55,             // MOV $55,MC0: four times
                0x8000_0000 | 10 << 26 | 2, // MVI 2,LOP
                1 << 12 | 11 << 8 | 5,      // MOV 5,TOP
                1 << 12 | 1 << 8 | 0x66,    // 5: MOV $66,MC1: three times
                0xE000_0000,                // BTM
                0,
                0xD000_000B,             // JMP 11
                1 << 12 | 2 << 8 | 0x77, // MOV $77,MC2 in the delay slot
                1 << 12 | 2 << 8 | 0x11, // skipped
                0xF000_0000,
            ],
            &[],
        );
        let mut count = |bank: u32, val: u32| {
            dsp.write_address(bank << 6);
            (0..64).filter(|_| dsp.read_data() == val).count()
        };
        assert_eq!(count(0, 0x55), 4);
        assert_eq!(count(1, 0x66), 3);
        assert_eq!(count(2, 0x77), 1);
        assert_eq!(count(2, 0x11), 0);
    }

    #[test]
    fn conditional_load() {
        // SUB of equal numbers sets Z
        let mut dsp = run(
            &[
                3 << 17,                                     // MOV M0,A
                3 << 23,                                     // MOV M0,P
                5 << 26,                                     // SUB
                0x8200_0000 | 0x21 << 19 | 1 << 26 | 0x1234, // MVI $1234,MC1,Z
                0x8200_0000 | 0x01 << 19 | 1 << 26 | 0x4321, // MVI $4321,MC1,NZ
                0xF000_0000,
            ],
            &[(0, 99)],
        );
        dsp.write_address(0x40);
        assert_eq!(dsp.read_data(), 0x1234);
        assert_eq!(dsp.read_data(), 0);
    }
}

//! Boards made for one or a few games without a license: 83 (Yoko), 56 and 142
//! (Kaiser), 91, 117, 193 (NTDEC) and 222

use super::banks::Banks;
use super::{horizontal_if, mirroring_of, Low};
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Unlicensed {
    registers: [u8; 16],
    /// The register that the next write is for, or the way that the banks work
    mode: u8,
    latch: u16,
    counter: u16,
    on: bool,
    /// 117 stops after each interrupt until the game starts it again.
    is_started: bool,
    pub irq: bool,
}

/// The counter of 91, which cannot be set
const LINES_91: u16 = 8;

impl Unlicensed {
    pub fn power_on(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        match number {
            56 | 142 => {
                self.select_kaiser(banks);
                banks.set_prg(0xE000, 8, -1);
            }
            83 => self.select_yoko(banks, ppu),
            117 | 193 => banks.set_prg(0x8000, 32, -1),
            _ => banks.set_prg(0xC000, 16, -1),
        }
    }

    pub fn write(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let v = value as i32;
        match number {
            56 | 142 => self.write_kaiser(number, address, value, banks, ppu),
            83 => self.write_yoko(address, value, banks, ppu),
            91 => match address & 0xF003 {
                0x6000..=0x6003 => banks.set_chr(ppu, (address as usize & 3) * 0x800, 2, v),
                0x7000 | 0x7001 => banks.set_prg(0x8000 + (address & 1) * 0x2000, 8, v & 0xF),
                0x7002 => (self.on, self.irq) = (false, false),
                0x7003 => (self.on, self.counter) = (true, LINES_91),
                _ => {}
            },
            117 => match address {
                0x8000..=0x8003 => banks.set_prg(0x8000 + (address & 3) * 0x2000, 8, v),
                0xA000..=0xA007 => banks.set_chr(ppu, (address as usize & 7) * 0x400, 1, v),
                0xC001 => self.latch = value as u16,
                0xC002 => self.irq = false,
                0xC003 => (self.counter, self.is_started) = (self.latch, true),
                0xD000 => ppu.set_mirroring(horizontal_if(value & 1 != 0)),
                0xE000 => (self.on, self.irq) = (value & 1 != 0, false),
                _ => {}
            },
            193 => match address & 0xE003 {
                0x6000 => banks.set_chr(ppu, 0, 4, v >> 2),
                0x6001 | 0x6002 => {
                    banks.set_chr(ppu, (address as usize & 3) * 0x800 + 0x800, 2, v >> 1)
                }
                0x6003 => banks.set_prg(0x8000, 8, v),
                _ => {}
            },
            // 222
            _ => match address & 0xF003 {
                0x8000 => banks.set_prg(0x8000, 8, v),
                0x9000 => ppu.set_mirroring(horizontal_if(value & 1 != 0)),
                0xA000 => banks.set_prg(0xA000, 8, v),
                register @ (0xB000..=0xE002) if register & 1 == 0 => {
                    let window = (register as usize >> 12) - 0xB;
                    let window = window * 2 + (register as usize >> 1 & 1);
                    banks.set_chr(ppu, window * 0x400, 1, v);
                }
                0xF000 => (self.counter, self.irq) = (value as u16, false),
                _ => {}
            },
        }
    }

    fn write_kaiser(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        match address >> 12 {
            // Four bits at a time
            digit @ 8..=0xB => {
                let shift = (digit - 8) * 4;
                self.latch = self.latch & !(0xF << shift) | (value as u16 & 0xF) << shift;
            }
            0xC => {
                self.on = value & 2 != 0;
                self.irq = false;
                if self.on {
                    self.counter = self.latch;
                }
            }
            0xD => self.irq = false,
            0xE => self.mode = value & 7,
            0xF => {
                match self.mode {
                    register @ 1..=4 => {
                        let bank = &mut self.registers[register as usize - 1];
                        *bank = *bank & 0x10 | value & 0xF;
                    }
                    5 => self.is_started = value & 4 != 0,
                    _ => {}
                }
                if number == 56 {
                    match address & 0xFC00 {
                        0xF000 => {
                            let bank = &mut self.registers[address as usize & 3];
                            *bank = value & 0x10 | *bank & 0xF;
                        }
                        0xF800 => ppu.set_mirroring(horizontal_if(value & 1 == 0)),
                        0xFC00 => {
                            let window = address as usize & 7;
                            banks.set_chr(ppu, window * 0x400, 1, value as i32);
                        }
                        _ => {}
                    }
                }
                self.select_kaiser(banks);
            }
            _ => {}
        }
    }

    fn select_kaiser(&self, banks: &mut Banks) {
        for (window, &bank) in self.registers[..3].iter().enumerate() {
            banks.set_prg(0x8000 + window as u16 * 0x2000, 8, bank as i32);
        }
    }

    fn write_yoko(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        const PROGRAM_MODE: u8 = 0x40;
        let r = &mut self.registers;
        match address {
            0x5100..=0x5103 => {
                r[12 + (address as usize & 3)] = value;
                return;
            }
            0x8000 | 0xB000 | 0xB0FF | 0xB1FF => {
                // Only games with small banks write to the registers 2 to 5.
                if address == 0x8000 {
                    self.is_started = true;
                }
                r[11] = value;
                self.mode |= PROGRAM_MODE;
            }
            0x8100 => self.mode = value | self.mode & PROGRAM_MODE,
            0x8200 => {
                self.counter = self.counter & 0xFF00 | value as u16;
                self.irq = false;
                return;
            }
            0x8201 => {
                self.on = self.mode & 0x80 != 0;
                self.counter = self.counter & 0xFF | (value as u16) << 8;
                return;
            }
            0x8300..=0x8302 => {
                self.mode &= !PROGRAM_MODE;
                r[8 + (address as usize & 3)] = value;
            }
            0x8310..=0x8317 => {
                r[address as usize & 7] = value;
                if (0x8312..=0x8315).contains(&address) {
                    self.latch = 1;
                }
            }
            _ => return,
        }
        self.select_yoko(banks, ppu);
    }

    fn select_yoko(&self, banks: &mut Banks, ppu: &mut Ppu) {
        ppu.set_mirroring(mirroring_of(self.mode));
        let r = self.registers.map(i32::from);
        let has_large_banks = self.is_started && self.latch == 0;
        if has_large_banks {
            for (window, register) in [0, 1, 6, 7].into_iter().enumerate() {
                banks.set_chr(ppu, window * 0x800, 2, r[register]);
            }
        } else {
            for (window, &bank) in r[..8].iter().enumerate() {
                banks.set_chr(ppu, window * 0x400, 1, bank | (r[11] & 0x30) << 4);
            }
        }
        if self.mode & 0x40 != 0 {
            banks.set_prg(0x8000, 16, r[11] & 0x3F);
            banks.set_prg(0xC000, 16, r[11] & 0x30 | 0xF);
        } else {
            for (window, &bank) in r[8..11].iter().enumerate() {
                banks.set_prg(0x8000 + window as u16 * 0x2000, 8, bank);
            }
            banks.set_prg(0xE000, 8, -1);
        }
    }

    pub fn read(&self, number: u16, address: u16, open_bus: u8) -> Option<u8> {
        match (number, address) {
            // Two switches
            (83, 0x5000) => Some(open_bus & 0xFC),
            (83, 0x5100..=0x5103) => Some(self.registers[12 + (address as usize & 3)]),
            _ => None,
        }
    }

    pub fn low(&self, number: u16, address: u16, banks: &Banks) -> Low {
        if matches!(number, 56 | 142) && self.is_started {
            return Low::Rom(banks.prg_byte(self.registers[3] as usize, address));
        }
        Low::Ram(0)
    }

    /// The PPU has read the patterns of another line.
    pub fn count_line(&mut self, number: u16) {
        match number {
            91 => {
                self.counter = match self.counter {
                    0 => LINES_91 - 1,
                    counter => counter - 1,
                };
                self.irq |= self.on && self.counter == 0;
            }
            117 if self.on && self.is_started && self.counter > 0 => {
                self.counter -= 1;
                if self.counter == 0 {
                    (self.irq, self.is_started) = (true, false);
                }
            }
            222 if self.counter > 0 => {
                self.counter += 1;
                if self.counter >= 240 {
                    (self.irq, self.counter) = (true, 0);
                }
            }
            _ => {}
        }
    }

    pub fn clock(&mut self, number: u16, cycles: u32) {
        if !self.on {
            return;
        }
        match number {
            56 | 142 => {
                let (counter, is_over) = self.counter.overflowing_add(cycles as u16);
                self.counter = counter;
                if is_over || counter == 0xFFFF {
                    (self.counter, self.on, self.irq) = (self.latch, false, true);
                }
            }
            83 => {
                let (counter, is_over) = self.counter.overflowing_sub(cycles as u16);
                self.counter = counter;
                if is_over || counter == 0 {
                    (self.counter, self.on, self.irq) = (0xFFFF, false, true);
                }
            }
            _ => {}
        }
    }
}

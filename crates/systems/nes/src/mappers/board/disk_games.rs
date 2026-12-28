//! Boards for copies of games that came on a disk: 40, 43 and 50 for Super Mario Bros. 2
//! from Japan, and 42 for others. They have ROM at $6000 and a timer.
//!
//! Sources: the pages "INES Mapper 040", "042", "043" and "050" of the NESdev wiki, and
//! MAME (BSD-3-Clause), src/devices/bus/nes/bootleg.cpp, copyright Fabio Priuli.

use super::banks::Banks;
use super::{horizontal_if, Low};
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskGame {
    pub irq: bool,
    submapper: u8,
    /// The bank of 8 KB at $6000
    low_bank: u8,
    /// The bank of 8 KB at $C000 on 40
    bank: u8,
    /// The game that is chosen on the board with several games (submapper 1 of 40)
    outer: u8,
    counter: u16,
    on: bool,
}

/// 43 connects the lines of the bank at $C000 through other logic.
const BANKS_43: [i32; 8] = [4, 3, 4, 4, 4, 7, 5, 6];

fn set_windows(banks: &mut Banks, windows: [i32; 4]) {
    for (address, bank) in [0x8000, 0xA000, 0xC000, 0xE000].into_iter().zip(windows) {
        banks.set_prg(address, 8, bank);
    }
}

impl DiskGame {
    pub fn power_on(&mut self, (number, submapper): (u16, u8), banks: &mut Banks) {
        self.submapper = submapper;
        match number {
            40 => {
                self.low_bank = 6;
                self.select_40(banks);
            }
            42 => banks.set_prg(0x8000, 32, -1),
            43 => {
                self.low_bank = 2;
                set_windows(banks, [1, 0, BANKS_43[0], 9]);
            }
            _ => {
                self.low_bank = 0xF;
                set_windows(banks, [8, 9, 0, 0xB]);
            }
        }
    }

    fn select_40(&self, banks: &mut Banks) {
        let outer = self.outer as i32;
        if outer & 8 == 0 {
            return set_windows(banks, [4, 5, self.bank as i32, 7]);
        }
        // The other games are in the second 64 KB, with 16 or 32 KB each.
        let bank = 4 | outer >> 5 & 3;
        if outer & 0x10 != 0 {
            banks.set_prg(0x8000, 32, bank >> 1);
        } else {
            banks.set_prg(0x8000, 16, bank);
            banks.set_prg(0xC000, 16, bank);
        }
    }

    /// The timer starts at 0 again when it is turned off.
    fn turn_timer(&mut self, on: bool) {
        self.on = on;
        if !on {
            (self.counter, self.irq) = (0, false);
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
        match number {
            40 => match address & 0xE000 {
                0x8000 => self.turn_timer(false),
                0xA000 => self.turn_timer(true),
                0xC000 if self.submapper == 1 => {
                    self.outer = address as u8;
                    self.select_40(banks);
                    banks.set_chr(ppu, 0, 8, self.outer as i32 >> 1 & 3);
                    ppu.set_mirroring(horizontal_if(self.outer & 1 != 0));
                }
                0xE000 => {
                    self.bank = value & 7;
                    self.select_40(banks);
                }
                _ => {}
            },
            42 => match address & 0xE003 {
                0x8000 => banks.set_chr(ppu, 0, 8, value as i32 & 0xF),
                0xE000 => self.low_bank = value & 0xF,
                0xE001 => ppu.set_mirroring(horizontal_if(value & 8 != 0)),
                0xE002 => self.turn_timer(value & 2 != 0),
                _ => {}
            },
            43 => match address & 0x71FF {
                0x4022 => banks.set_prg(0xC000, 8, BANKS_43[value as usize & 7]),
                // The second address is that of another board.
                0x4122 => self.turn_timer(value & 1 != 0),
                0x0122 if address >= 0x8000 => self.turn_timer(value & 1 != 0),
                _ => {}
            },
            _ if address >= 0x6000 => {}
            _ => match address & 0x4120 {
                0x4020 => {
                    let v = value as i32;
                    banks.set_prg(0xC000, 8, v & 8 | (v & 1) << 2 | v >> 1 & 3);
                }
                0x4120 => self.turn_timer(value & 1 != 0),
                _ => {}
            },
        }
    }

    pub fn clock(&mut self, number: u16, cycles: u32) {
        if !self.on {
            return;
        }
        for _ in 0..cycles {
            let count = self.counter.wrapping_add(1);
            match number {
                // The upper bits of the counter are the line for the interrupt.
                40 => {
                    self.counter = count & 0x1FFF;
                    self.irq = self.counter & 0x1000 != 0;
                }
                42 => {
                    self.counter = count & 0x7FFF;
                    self.irq = self.counter & 0x6000 == 0x6000;
                }
                43 => {
                    self.counter = count & 0xFFF;
                    self.irq |= self.counter == 0;
                }
                _ => {
                    self.counter = count;
                    self.irq |= count == 0x1000;
                }
            }
        }
    }

    /// 43 has 2 KB more of ROM at $5000, which is there twice.
    pub fn read(&self, number: u16, address: u16, banks: &Banks) -> Option<u8> {
        let is_rom = number == 43 && (0x5000..0x6000).contains(&address);
        is_rom.then(|| banks.prg_byte(8, address & 0x7FF))
    }

    pub fn low(&self, address: u16, banks: &Banks) -> Low {
        Low::Rom(banks.prg_byte(self.low_bank as usize, address))
    }
}

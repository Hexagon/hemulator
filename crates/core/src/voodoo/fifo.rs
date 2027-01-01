//! Command FIFO of the Voodoo2, section 11, and those of the Voodoo3, section 12 of
//! its manual: the CPU writes packets into the frame buffer memory and the chip reads
//! them

use super::registers::*;
use super::{Chip, Command};

/// Registers of the FIFO. Addresses are in bytes.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct CommandFifo {
    base: u32,
    /// First address after the FIFO
    end: u32,
    read: u32,
    /// All words up to `lowest` are written, and none after `highest`
    lowest: u32,
    highest: u32,
    depth: u32,
    holes: u32,
    /// Return address of the JSR packet
    caller: u32,
    /// The size register of the Voodoo3, which also turns the FIFO on
    #[serde(default)]
    size: u32,
}

impl CommandFifo {
    pub fn read(&self, register: usize) -> u32 {
        match register {
            CMD_FIFO_READ => self.read,
            CMD_FIFO_MIN => self.lowest,
            CMD_FIFO_MAX => self.highest,
            CMD_FIFO_DEPTH => self.depth,
            CMD_FIFO_HOLES => self.holes,
            _ => 0,
        }
    }

    pub fn write(&mut self, register: usize, value: u32) {
        match register {
            CMD_FIFO_BASE => {
                self.base = (value & 0x3FF) << 12;
                self.end = ((value >> 16 & 0x3FF) + 1) << 12;
            }
            CMD_FIFO_BUMP => self.depth += value & 0xFFFF,
            CMD_FIFO_READ => self.read = value,
            CMD_FIFO_MIN => self.lowest = value,
            CMD_FIFO_MAX => self.highest = value,
            CMD_FIFO_DEPTH => self.depth = value & 0xF_FFFF,
            _ => self.holes = value & 0xFFFF,
        }
    }

    /// One of the registers of the Voodoo3: their addresses divided by 4, from the base
    pub fn read_avenger(&self, register: usize) -> u32 {
        match register {
            0 => self.base >> 12,
            1 => self.size,
            3 => self.read,
            5 => self.lowest.wrapping_add(4),
            7 => self.highest.wrapping_add(4),
            // Nothing is in the chip.
            8 => 0x1200_0000 | u32::from(self.depth == 0) << 26,
            9 => self.depth,
            10 => self.holes,
            _ => 0,
        }
    }

    pub fn write_avenger(&mut self, register: usize, value: u32) {
        match register {
            0 => self.base = value << 12 & 0xFF_F000,
            1 => self.size = value & 0x7FF,
            2 => self.depth = self.depth.saturating_add(value & 0xFFFF),
            3 => self.read = value & 0x1FF_FFFC,
            5 => self.lowest = value & !3,
            7 => self.highest = value & !3,
            9 => self.depth = value & 0xF_FFFF,
            10 => self.holes = value & 0xFFFF,
            _ => {}
        }
        self.end = self.base + (((self.size & 0xFF) + 1) << 12);
    }

    /// Whether an FIFO of the Voodoo3 is on, and in the memory of the card
    // TODO: a FIFO in the memory of the computer, which only AGP cards have
    pub fn is_on(&self) -> bool {
        self.size >> 8 & 3 == 1
    }

    pub fn is_empty(&self) -> bool {
        self.depth == 0
    }

    /// Whether the chip watches writes to this address
    pub fn watches(&self, address: u32) -> bool {
        self.is_on() && self.size & 1 << 10 == 0 && (self.base..self.end).contains(&address)
    }

    /// Note a write to count the words without a gap
    pub fn written(&mut self, address: u32) {
        if address == self.highest.wrapping_add(4) && self.holes == 0 {
            self.lowest = address;
            self.highest = address;
            self.depth += 1;
        } else if address < self.lowest {
            // Start again at the bottom, after a jump there
            if self.holes == 0 {
                self.lowest = self.base;
                self.holes = (address - self.base) / 4;
                self.highest = address;
                self.depth += u32::from(self.holes == 0);
            }
        } else if address < self.highest {
            self.holes = self.holes.saturating_sub(1);
            if self.holes == 0 {
                self.depth += (self.highest - self.lowest) / 4;
                self.lowest = self.highest;
            }
        } else if address > self.highest {
            self.holes += (address - self.highest) / 4 - 1;
            self.highest = address;
            if self.holes == 0 {
                self.depth += (self.highest - self.lowest) / 4;
                self.lowest = self.highest;
            }
        }
    }
}

impl Chip {
    fn load_word(&self, address: u32) -> u32 {
        let shared = &self.pool.shared;
        let index = address as usize / 2;
        u32::from(shared.load(index)) | u32::from(shared.load(index + 1)) << 16
    }

    /// Write by the CPU to the window of the FIFO
    pub(super) fn store_command(&mut self, offset: u32, value: u32) {
        let address = self.fifo.base + offset;
        if self.fifo.end > self.fifo.base && address >= self.fifo.end {
            return;
        }
        let shared = &self.pool.shared;
        shared.store(address as usize / 2, value as u16);
        shared.store(address as usize / 2 + 1, (value >> 16) as u16);
        if self.registers[FBI_INIT7] & 1 << 10 == 0 {
            self.fifo.written(address);
        }
        self.run_command_fifo();
    }

    /// Carry out the complete packets
    pub(super) fn run_command_fifo(&mut self) {
        if self.v3.is_none() {
            return self.run_packets();
        }
        self.run_packets();
        self.exchange_fifos();
        self.run_packets();
        self.exchange_fifos();
    }

    /// Put the second FIFO of the Voodoo3 in the place of the first
    fn exchange_fifos(&mut self) {
        if let Some(parts) = &mut self.v3 {
            std::mem::swap(&mut self.fifo, &mut parts.second_fifo);
        }
    }

    fn run_packets(&mut self) {
        while self.blocked.is_none()
            && self.fifo.depth > 0
            && match self.v3 {
                Some(_) => self.fifo.is_on(),
                None => self.registers[FBI_INIT7] & COMMAND_FIFO != 0,
            }
        {
            let header = self.load_word(self.fifo.read);
            let words = packet_words(header);
            if self.fifo.depth < words {
                return;
            }
            let start = self.fifo.read;
            self.fifo.read = start.wrapping_add(words * 4);
            self.fifo.depth -= words;
            self.run_packet(header, start + 4);
        }
    }

    fn command_register(&mut self, target: u32, value: u32) {
        let register = target as usize & 0xFF;
        if self.v3.is_some() {
            return self.execute(if target & 1 << 11 != 0 {
                Command::Blit {
                    register: register as u8,
                    value,
                }
            } else {
                Command::Register {
                    address: target << 2,
                    value,
                }
            });
        }
        // The control registers cannot be reached this way
        if immediate(register) {
            return;
        }
        if register == SWAP_BUFFER_CMD {
            self.swaps_pending += 1;
        }
        self.execute(Command::Register {
            address: target << 2,
            value,
        });
    }

    fn run_packet(&mut self, header: u32, data: u32) {
        let mut next = data;
        let mut word = |chip: &Self| {
            let value = chip.load_word(next);
            next += 4;
            value
        };
        match header & 7 {
            0 => {
                let target = header >> 6 << 2 & 0x1FF_FFFC;
                match header >> 3 & 7 {
                    1 => {
                        self.fifo.caller = self.fifo.read;
                        self.fifo.read = target;
                    }
                    2 => self.fifo.read = self.fifo.caller,
                    3 => self.fifo.read = target,
                    _ => {}
                }
            }
            1 => {
                let base = header >> 3 & 0xFFF;
                let step = header >> 15 & 1;
                for index in 0..header >> 16 {
                    let value = word(self);
                    self.command_register(base + index * step, value);
                }
            }
            2 => {
                let second = match self.v3 {
                    Some(_) => 1 << 11 | super::avenger::FIRST_BLIT,
                    None => BLT_SRC_BASE as u32,
                };
                for index in (0..29).filter(|index| header >> (3 + index) & 1 != 0) {
                    let value = word(self);
                    self.command_register(second + index, value);
                }
            }
            3 => self.run_vertices(header, word),
            4 => {
                let base = header >> 3 & 0xFFF;
                for index in (0..14).filter(|index| header >> (15 + index) & 1 != 0) {
                    let value = word(self);
                    self.command_register(base + index, value);
                }
            }
            5 => {
                let start = word(self) & 0x1FF_FFFC;
                for index in 0..header >> 3 & 0x7_FFFF {
                    let value = word(self);
                    // A set bit keeps a byte as it is.
                    let kept = header >> if index == 0 { 26 } else { 22 } & 15;
                    let offset = start + index * 4;
                    let command = match header >> 30 {
                        0 if self.v3.is_some() => Command::Memory {
                            address: offset,
                            value,
                            bytes: !kept as u8 & 15,
                        },
                        1 if self.v3.is_some() => Command::Yuv { offset, value },
                        2 => Command::Frame {
                            offset: offset & self.model.frame_window(),
                            value,
                            lanes: 3 & !(kept & 1 | kept >> 1 & 2),
                        },
                        3 => Command::Texture {
                            offset: offset & 0x7F_FFFC,
                            value,
                        },
                        _ => continue,
                    };
                    self.execute(command);
                }
            }
            // TODO: packet type 6, which gets data from the memory of the computer
            _ => {}
        }
    }

    /// Packet type 3: corners for the setup unit
    fn run_vertices(&mut self, header: u32, mut word: impl FnMut(&Self) -> u32) {
        let mode = header >> 10 & 0xFF | (header >> 22 & 15) << 16;
        self.set_setup(SETUP_MODE, mode);
        let command = header >> 3 & 7;
        for corner in 0..header >> 6 & 15 {
            for register in vertex_registers(header) {
                let value = word(self);
                self.set_setup(register, value);
            }
            let begin = match command {
                0 => corner % 3 == 0,
                1 => corner == 0,
                _ => false,
            };
            self.set_setup(if begin { BEGIN_TRI_CMD } else { DRAW_TRI_CMD }, 0);
        }
    }
}

/// Registers that each corner of packet type 3 sets
fn vertex_registers(header: u32) -> impl Iterator<Item = usize> {
    let packed = header & 1 << 28 != 0;
    let has = move |bit: u32| header >> (10 + bit) & 1 != 0;
    let color = has(0);
    let alpha = has(1);
    [
        (SETUP_X, true),
        (SETUP_X + 1, true),
        (SETUP_ARGB, packed && (color || alpha)),
        (SETUP_RED, !packed && color),
        (SETUP_RED + 1, !packed && color),
        (SETUP_RED + 2, !packed && color),
        (SETUP_RED + 3, !packed && alpha),
        (SETUP_Z, has(2)),
        (SETUP_Z + 1, has(3)),
        (SETUP_Z + 2, has(4)),
        (SETUP_Z + 3, has(5)),
        (SETUP_Z + 4, has(5)),
        (SETUP_Z + 5, has(6)),
        (SETUP_Z + 6, has(7)),
        (SETUP_Z + 7, has(7)),
    ]
    .into_iter()
    .filter_map(|(register, present)| present.then_some(register))
}

/// Length of a packet with its header
fn packet_words(header: u32) -> u32 {
    match header & 7 {
        0 => 1 + u32::from(header >> 3 & 7 == 4),
        1 => 1 + (header >> 16),
        2 => 1 + (header >> 3).count_ones(),
        3 => {
            let corner = vertex_registers(header).count() as u32;
            1 + (header >> 6 & 15) * corner + (header >> 29)
        }
        4 => 1 + (header >> 15 & 0x3FFF).count_ones() + (header >> 29),
        5 => 2 + (header >> 3 & 0x7_FFFF),
        6 => 5,
        _ => 1,
    }
}

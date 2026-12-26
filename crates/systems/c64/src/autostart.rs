//! Loading programs straight into the memory
//!
//! A PRG file is what a LOAD command would have read: a load address and the
//! bytes that go there. The program is put into memory once BASIC is ready,
//! and started by typing the command for it.

use crate::hardware::Hardware;
use emu_core::serde_state::Blob;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Start of BASIC programs
const BASIC_START: u16 = 0x0801;
/// KERNAL's keyboard buffer and the number of characters in it
const KEY_BUFFER: usize = 0x0277;
const KEY_COUNT: usize = 0x00C6;
const SCREEN: usize = 0x0400;
/// "READY." in screen codes
const READY: [u8; 6] = [18, 5, 1, 4, 25, 46];

/// Device to load from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Disk,
    Tape,
}

/// Things to do, one after the other whenever BASIC is ready
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Autostart {
    program: Option<Blob<u8>>,
    /// Commands to type, of at most ten characters: the size of the buffer
    commands: VecDeque<Vec<u8>>,
}

impl Autostart {
    /// Put a PRG file into memory and run it.
    pub fn program(data: &[u8]) -> Self {
        Self {
            program: Some(Blob(data.to_vec())),
            commands: VecDeque::new(),
        }
    }

    /// Load the first program from a device and run it.
    pub fn load(device: Device) -> Self {
        let command: &[u8] = match device {
            // LOAD"*",8,1 with the abbreviation for LOAD
            Device::Disk => b"L\xCF\"*\",8,1\r",
            Device::Tape => b"LOAD\r",
        };
        Self {
            program: None,
            commands: [command.to_vec(), b"RUN\r".to_vec()].into(),
        }
    }

    /// The user has taken over the keyboard.
    pub fn cancel_commands(&mut self) {
        if self.program.is_none() {
            self.commands.clear();
        }
    }

    pub fn is_done(&self) -> bool {
        self.program.is_none() && self.commands.is_empty()
    }

    /// Call this once per frame.
    pub fn update(&mut self, hardware: &mut Hardware) {
        if self.is_done() || !basic_is_ready(hardware) {
            return;
        }
        if let Some(Blob(program)) = self.program.take() {
            let start = u16::from_le_bytes([program[0], program[1]]);
            // Some files start a little before the BASIC program
            let end = start as usize + program.len() - 2;
            let is_basic = start <= BASIC_START && end > BASIC_START as usize + 2;
            load(hardware, start, &program[2..], is_basic);
            self.commands.push_back(if is_basic {
                b"RUN\r".to_vec()
            } else {
                format!("SYS{start}\r").into_bytes()
            });
        }
        if let Some(command) = self.commands.pop_front() {
            hardware.ram[KEY_BUFFER..][..command.len()].copy_from_slice(&command);
            hardware.ram[KEY_COUNT] = command.len() as u8;
        }
    }
}

/// Whether BASIC has printed READY. and waits at the start of the next line.
fn basic_is_ready(hardware: &Hardware) -> bool {
    let ram = &hardware.ram;
    let (row, column) = (ram[0xD6] as usize, ram[0xD3]);
    let cursor_on = ram[0xCC] == 0 && ram[KEY_COUNT] == 0;
    cursor_on
        && column == 0
        && (1..25).contains(&row)
        && ram[SCREEN + (row - 1) * 40..][..6] == READY
}

fn load(hardware: &mut Hardware, start: u16, data: &[u8], is_basic: bool) {
    let mut addr = start;
    for &byte in data {
        hardware.ram[addr as usize] = byte;
        addr = addr.wrapping_add(1);
    }
    let [low, high] = addr.to_le_bytes();
    let pointers: &[usize] = if is_basic {
        // Start of variables, arrays and free memory, and end of the load
        &[0x2D, 0x2F, 0x31, 0xAE]
    } else {
        &[0xAE]
    };
    for &pointer in pointers {
        hardware.ram[pointer] = low;
        hardware.ram[pointer + 1] = high;
    }
    // Programs load their other files from the device they came from: what
    // LOAD"name",8,1 leaves in the status, the file number, the secondary
    // address and the device
    for (addr, value) in [(0x90, 0x40), (0xB8, 1), (0xB9, 1), (0xBA, 8)] {
        hardware.ram[addr] = value;
    }
}

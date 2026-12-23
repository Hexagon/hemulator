//! Loading programs straight into the memory
//!
//! A PRG file is what a LOAD command would have read: a load address and the
//! bytes that go there. The program is put into memory once BASIC is ready,
//! and started by typing the command for it.

use crate::hardware::Hardware;

/// Start of BASIC programs
const BASIC_START: u16 = 0x0801;
/// KERNAL's keyboard buffer and the number of characters in it
const KEY_BUFFER: usize = 0x0277;
const KEY_COUNT: usize = 0x00C6;
const SCREEN: usize = 0x0400;
/// "READY." in screen codes
const READY: [u8; 6] = [18, 5, 1, 4, 25, 46];

/// Commands waiting to be typed
#[derive(Debug, Clone, Default)]
pub struct Autostart {
    program: Option<Vec<u8>>,
    text: Vec<u8>,
}

impl Autostart {
    /// Load a PRG file and run it.
    pub fn program(data: &[u8]) -> Option<Self> {
        (data.len() > 2).then(|| Self {
            program: Some(data.to_vec()),
            text: Vec::new(),
        })
    }

    pub fn is_done(&self) -> bool {
        self.program.is_none() && self.text.is_empty()
    }

    /// Call this once per frame.
    pub fn update(&mut self, hardware: &mut Hardware) {
        if self.is_done() || !basic_is_ready(hardware) {
            return;
        }
        if let Some(program) = self.program.take() {
            let start = u16::from_le_bytes([program[0], program[1]]);
            // Some files start a little before the BASIC program
            let end = start as usize + program.len() - 2;
            let is_basic = start <= BASIC_START && end > BASIC_START as usize + 2;
            load(hardware, start, &program[2..], is_basic);
            self.text = if is_basic {
                b"RUN\r".to_vec()
            } else {
                format!("SYS{start}\r").into_bytes()
            };
        }
        // The buffer holds ten characters
        let count = self.text.len().min(10);
        for (i, c) in self.text.drain(..count).enumerate() {
            hardware.ram[KEY_BUFFER + i] = c;
        }
        hardware.ram[KEY_COUNT] = count as u8;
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
}

//! Loading the first program of a tape by itself, by typing the command for it

use crate::bus::{Bus, Device};
use emu_core::cassette::cas::FileType;
use emu_core::cpu_z80::MemoryZ80;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Hook that the BIOS calls when a program waits for a key
const H_CHGE: u16 = 0xFDC2;
/// BIOS routine that tells whether there is a key. Another BASIC waits by calling
/// it over and over.
const CHSNS: u16 = 0x009C;
const WAITING_CALLS: u32 = 50;
/// Pointers to where the next key goes in the keyboard buffer, and comes from
const PUTPNT: u16 = 0xF3F8;
const GETPNT: u16 = 0xF3FA;
/// Keyboard buffer
const KEYBUF: u16 = 0xFBF0;
const KEYBUF_SIZE: usize = 40;

/// Commands to type, one each time that BASIC waits for a line
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Autostart {
    commands: VecDeque<Vec<u8>>,
    /// Calls of CHSNS since the last command
    calls: u32,
}

impl Autostart {
    pub fn tape(file: FileType) -> Self {
        let commands: &[&[u8]] = match file {
            FileType::Ascii => &[b"RUN\"CAS:\"\r"],
            FileType::Binary => &[b"BLOAD\"CAS:\",R\r"],
            FileType::Basic => &[b"CLOAD\r", b"RUN\r"],
        };
        Self {
            commands: commands.iter().map(|c| c.to_vec()).collect(),
            calls: 0,
        }
    }

    pub fn is_done(&self) -> bool {
        self.commands.is_empty()
    }

    /// Call this before each instruction until it is done
    #[inline]
    pub fn update(&mut self, pc: u16, bus: &mut Bus) {
        if pc == CHSNS && bus.pages()[0] == Device::MainRom {
            self.calls += 1;
        }
        if pc == H_CHGE || self.calls > WAITING_CALLS {
            self.type_command(bus);
        }
    }

    fn type_command(&mut self, bus: &mut Bus) {
        self.calls = 0;
        let word = |at: u16| u16::from_le_bytes([bus.peek(at), bus.peek(at + 1)]);
        if word(PUTPNT) != word(GETPNT) {
            return; // there are keys left to read
        }
        let Some(command) = self.commands.pop_front() else {
            return;
        };
        debug_assert!(command.len() < KEYBUF_SIZE);
        for (address, &key) in (KEYBUF..).zip(&command) {
            bus.write(address, key);
        }
        let end = KEYBUF + command.len() as u16;
        for (pointer, value) in [(GETPNT, KEYBUF), (PUTPNT, end)] {
            let [low, high] = value.to_le_bytes();
            bus.write(pointer, low);
            bus.write(pointer + 1, high);
        }
    }
}

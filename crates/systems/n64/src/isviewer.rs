//! IS-Viewer 64 debug console.
//!
//! The IS-Viewer was a development cartridge adapter that exposed a small
//! memory window in cartridge domain 1. Homebrew and test ROMs (libdragon,
//! n64-systemtest, ...) write text into the buffer at `0x13FF_0020` and then
//! write the byte count to `0x13FF_0014`, which "prints" the buffer.

use serde::{Deserialize, Serialize};

/// Physical base of the IS-Viewer register window.
pub const ISV_BASE: u32 = 0x13FF_0000;
/// Physical end (inclusive) of the IS-Viewer window.
pub const ISV_END: u32 = 0x13FF_FFFF;
/// Size of the IS-Viewer RAM window.
const ISV_SIZE: usize = 0x1_0000;
/// Halfword whose write prints the buffer (low half of the 0x14 length word).
const ISV_PRINT_HALF: usize = 0x16;
const ISV_BUF_OFFSET: usize = 0x20;

/// IS-Viewer 64 console device (a PI bus device).
///
/// Behaviour follows ares: writing the low half of the length register at
/// 0x14 prints the buffer from the read pointer (halfword at 0x04) up to the
/// written length and resets the pointer, which works for both libdragon
/// (byte count) and libultra (end pointer) conventions.
#[derive(Clone, Serialize, Deserialize)]
pub struct IsViewer {
    #[serde(with = "emu_core::serde_state::blob")]
    mem: Vec<u8>,
    /// PI cursor within the window.
    cursor: usize,
    /// Text printed so far and not yet taken by the frontend.
    output: String,
}

impl Default for IsViewer {
    fn default() -> Self {
        Self::new()
    }
}

impl IsViewer {
    pub fn new() -> Self {
        Self {
            mem: vec![0; ISV_SIZE],
            cursor: 0,
            output: String::new(),
        }
    }

    /// Whether the parts of a loaded state fit together.
    pub fn is_consistent(&self) -> bool {
        self.mem.len() == ISV_SIZE
    }

    /// True when the physical address lies in the IS-Viewer window.
    #[inline]
    pub fn contains(phys_addr: u32) -> bool {
        (ISV_BASE..=ISV_END).contains(&phys_addr)
    }

    /// PI address cycle.
    pub fn pi_address(&mut self, phys_addr: u32) -> bool {
        if !Self::contains(phys_addr) {
            return false;
        }
        self.cursor = (phys_addr & 0xFFFF) as usize;
        true
    }

    pub fn pi_read_half(&mut self) -> u16 {
        let o = self.cursor & 0xFFFE;
        self.cursor = (self.cursor + 2) & 0xFFFF;
        u16::from_be_bytes([self.mem[o], self.mem[o + 1]])
    }

    pub fn pi_write_half(&mut self, data: u16) {
        let o = self.cursor & 0xFFFE;
        self.cursor = (self.cursor + 2) & 0xFFFF;
        if o == ISV_PRINT_HALF {
            let from = u16::from_be_bytes([self.mem[4], self.mem[5]]) as usize;
            let to = data as usize;
            let bytes: Vec<u8> = (from..to)
                .map(|i| self.mem[(ISV_BUF_OFFSET + i) & 0xFFFF])
                .collect();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            emu_core::logging::log(
                emu_core::logging::LogCategory::Bus,
                emu_core::logging::LogLevel::Info,
                || format!("ISViewer: {}", text.trim_end()),
            );
            self.output.push_str(&text);
            self.mem[4..8].fill(0);
            return;
        }
        self.mem[o..o + 2].copy_from_slice(&data.to_be_bytes());
    }

    /// Side-effect free word read (debugger).
    pub fn peek_word(&self, phys_addr: u32) -> u32 {
        let o = (phys_addr & 0xFFFC) as usize;
        u32::from_be_bytes(self.mem[o..o + 4].try_into().unwrap())
    }

    /// Take all text printed since the last call.
    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.output)
    }

    pub fn reset(&mut self) {
        self.mem.fill(0);
        self.cursor = 0;
        self.output.clear();
    }
}

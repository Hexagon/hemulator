//! Starpath Supercharger: 6 KB of RAM, a 2 KB BIOS ROM and a tape input.
//!
//! Games came on tape. The images here hold the decoded loads, 8448 bytes
//! each: 32 pages of 256 bytes and a header page. Instead of the original
//! BIOS, which decodes the tape signal, a small one is built in that asks the
//! cartridge for the load.
//!
//! Without a write signal, the RAM is written in two steps: an access of
//! $1000-$10FF puts the low address byte in a latch, and the fifth address
//! after it is the one that gets the byte. An access of $1FF8 uses the latch
//! as the new configuration instead.

use serde::{Deserialize, Serialize};

pub const LOAD_SIZE: usize = 0x2100;
const HEADER: usize = 0x2000;

const BANK_SIZE: usize = 0x800;
const RAM_SIZE: usize = 3 * BANK_SIZE;
const PAGE_SIZE: usize = 0x100;

/// Number of the BIOS among the banks
const BIOS_BANK: usize = 3;
/// Banks at $1000 and $1800 for each configuration
const CONFIGURATIONS: [[usize; 2]; 8] = [
    [2, BIOS_BANK],
    [0, BIOS_BANK],
    [2, 0],
    [0, 2],
    [2, BIOS_BANK],
    [1, BIOS_BANK],
    [2, 1],
    [1, 2],
];

/// Address changes from the latch to the write
const WRITE_DELAY: u8 = 5;

const CONTROL: u16 = 0x1FF8;
/// Not on the real cartridge: the built-in BIOS writes the number of the
/// load it wants here and reads the start parameters from the vector area
const LOAD: u16 = 0x1FF9;
const PARAMETERS: usize = 0x7F0;

/// Built-in BIOS. Games jump to $F800 for another load, with its number in
/// $FA; $F807 is the reset entry.
#[rustfmt::skip]
const BIOS: &[u8] = &[
    0xA5, 0xFA,             // F800  LDA $FA
    0x4C, 0x14, 0xF8,       // F802  JMP load
    0xEA, 0xEA,             // F805
    0x78,                   // F807  SEI          reset
    0xD8,                   // F808  CLD
    0xA2, 0x00,             // F809  LDX #0
    0x8A,                   // F80B  TXA
    0x95, 0x00,             // F80C  STA 0,X      clear TIA and RAM
    0xE8,                   // F80E  INX
    0xD0, 0xFB,             // F80F  BNE $F80C
    0x4C, 0x14, 0xF8,       // F811  JMP load
    0xA2, 0x02,             // F814  LDX #2       load
    0x86, 0x01,             // F816  STX VBLANK
    0x8D, 0xF9, 0xFF,       // F818  STA LOAD
    0xA9, 0x00,             // F81B  LDA #0
    0xA2, 0x28,             // F81D  LDX #$28
    0x95, 0x04,             // F81F  STA $04,X    clear TIA
    0xCA,                   // F821  DEX
    0x10, 0xFB,             // F822  BPL $F81F
    0xA2, 0x1C,             // F824  LDX #$1C
    0x95, 0x81,             // F826  STA $81,X
    0xCA,                   // F828  DEX
    0x10, 0xFB,             // F829  BPL $F826
    0xA2, 0x05,             // F82B  LDX #5       copy the exit to RAM:
    0xBD, 0xF2, 0xFF,       // F82D  LDA $FFF2,X  CMP $FFF8, JMP entry
    0x95, 0xFA,             // F830  STA $FA,X
    0xCA,                   // F832  DEX
    0x10, 0xF8,             // F833  BPL $F82D
    0x9A,                   // F835  TXS
    0xAE, 0xF0, 0xFF,       // F836  LDX control
    0x86, 0x80,             // F839  STX $80
    0xBC, 0x00, 0xF0,       // F83B  LDY $F000,X  into the latch
    0xA0, 0x00,             // F83E  LDY #0
    0x4C, 0xFA, 0x00,       // F840  JMP $00FA
];
const RESET_ENTRY: u16 = 0xF807;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Supercharger {
    /// RAM and BIOS
    #[serde(with = "emu_core::serde_state::blob")]
    memory: Vec<u8>,
    banks: [usize; 2],
    write_enabled: bool,

    latch: u8,
    write_pending: bool,
    /// Address changes since the latch was loaded
    changes: u8,
    last_address: u16,
}

impl Supercharger {
    pub fn new() -> Self {
        let mut memory = vec![0; RAM_SIZE + BANK_SIZE];
        let bios = &mut memory[RAM_SIZE..];
        bios[..BIOS.len()].copy_from_slice(BIOS);
        let [low, high] = RESET_ENTRY.to_le_bytes();
        bios[0x7FC..].copy_from_slice(&[low, high, low, high]);
        Self {
            memory,
            banks: CONFIGURATIONS[0],
            write_enabled: false,
            latch: 0,
            write_pending: false,
            changes: 0,
            last_address: 0,
        }
    }

    fn offset(&self, addr: u16) -> usize {
        let addr = addr as usize & 0xFFF;
        self.banks[addr / BANK_SIZE] * BANK_SIZE + addr % BANK_SIZE
    }

    pub fn peek(&self, addr: u16) -> u8 {
        self.memory[self.offset(addr)]
    }

    fn configure(&mut self, control: u8) {
        self.banks = CONFIGURATIONS[control as usize >> 2 & 7];
        self.write_enabled = control & 0x02 != 0;
    }

    /// Track the changes on the address bus, inside and outside of the
    /// cartridge's window. Called at the end of each cycle.
    pub fn snoop(&mut self, addr: u16) {
        if addr != self.last_address {
            self.last_address = addr;
            self.changes = self.changes.saturating_add(1);
        }
    }

    pub fn access(&mut self, addr: u16, write: Option<u8>, image: &[u8]) -> Option<u8> {
        let addr = addr & 0x1FFF;
        if let (LOAD, Some(number)) = (addr, write) {
            if self.banks[1] == BIOS_BANK {
                self.load(number, image);
            }
            return None;
        }
        let changes = self
            .changes
            .saturating_add((addr != self.last_address) as u8);
        if changes > WRITE_DELAY {
            self.write_pending = false;
        }
        if addr & 0x0F00 == 0 && !(self.write_enabled && self.write_pending) {
            self.latch = addr as u8;
            self.write_pending = true;
            self.changes = 0;
            self.last_address = addr;
        } else if addr == CONTROL {
            self.write_pending = false;
            let val = self.peek(addr);
            self.configure(self.latch);
            return Some(val);
        } else if self.write_enabled && self.write_pending && changes == WRITE_DELAY {
            let offset = self.offset(addr);
            if offset < RAM_SIZE {
                self.memory[offset] = self.latch;
            }
            self.write_pending = false;
        }
        Some(self.peek(addr))
    }

    /// Copy a load into RAM, as the original BIOS does from tape.
    fn load(&mut self, number: u8, image: &[u8]) {
        let loads = || image.chunks(LOAD_SIZE).filter(|l| l.len() > HEADER + 0x40);
        let Some(load) = loads()
            .find(|l| l[HEADER + 5] == number)
            // The first load of a tape is the one to start with, whatever
            // its number is
            .or_else(|| if number == 0 { loads().next() } else { None })
        else {
            return;
        };
        let header = &load[HEADER..];
        let pages = header[3] as usize;
        for (page, data) in load[..HEADER].chunks(PAGE_SIZE).take(pages).enumerate() {
            let place = header[0x10 + page] as usize;
            let offset = (place & 3) * BANK_SIZE + (place >> 2 & 7) * PAGE_SIZE;
            if offset < RAM_SIZE {
                self.memory[offset..offset + PAGE_SIZE].copy_from_slice(data);
            }
        }
        const CMP_ABSOLUTE: u8 = 0xCD;
        const JMP: u8 = 0x4C;
        let [low, high] = CONTROL.to_le_bytes();
        let bios = &mut self.memory[RAM_SIZE + PARAMETERS..];
        bios[0] = header[2];
        bios[2..8].copy_from_slice(&[CMP_ABSOLUTE, low, high | 0xE0, JMP, header[0], header[1]]);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Cartridge, Scheme};
    use super::*;

    /// One load that places `pages` (bank, page, data)
    fn image(number: u8, start: u16, control: u8, pages: &[(u8, u8, &[u8])]) -> Vec<u8> {
        let mut image = vec![0; LOAD_SIZE];
        image[HEADER..HEADER + 2].copy_from_slice(&start.to_le_bytes());
        image[HEADER + 2] = control;
        image[HEADER + 3] = pages.len() as u8;
        image[HEADER + 5] = number;
        for (i, (bank, page, data)) in pages.iter().enumerate() {
            image[i * PAGE_SIZE..][..data.len()].copy_from_slice(data);
            image[HEADER + 0x10 + i] = page << 2 | bank;
        }
        image
    }

    /// The first load starts the program at $F000, which loads the second one
    /// through the BIOS. That one stores $42 in the cartridge's RAM.
    #[test]
    fn loads_and_writes() {
        // Bank 2 is at $F000, with the BIOS after it
        let first = [
            0xA9, 5, 0x85, 0xFA, // LDA #5, STA $FA
            0x4C, 0x00, 0xF8, // JMP $F800
        ];
        let mut tape = image(0, 0xF000, 0x10, &[(2, 0, &first)]);
        // CMP $F042 (latch $42), NOP, CMP $F203 (write), LDA $F203, STA $80
        let second = [
            0xCD, 0x42, 0xF0, 0xEA, 0xCD, 0x03, 0xF2, 0xAD, 0x03, 0xF2, 0x85, 0x80, 0x4C, 0x0C,
            0xF1,
        ];
        tape.extend(image(5, 0xF100, 0x0A, &[(2, 1, &second)]));

        let mut system = crate::Atari2600System::new();
        use emu_core::System;
        system.mount("Cartridge", &tape).unwrap();
        assert_eq!(
            system.debug_info().cartridge.unwrap().scheme,
            Scheme::Supercharger.name()
        );
        for _ in 0..3 {
            system.step_frame().unwrap();
        }
        let ram = system.debugger().unwrap().read_memory(0x80, 1).unwrap();
        assert_eq!(ram[0], 0x42);
    }

    #[test]
    fn unknown_loads_change_nothing() {
        let tape = image(3, 0xF000, 0, &[(0, 0, &[1; 256])]);
        let mut cartridge = Cartridge::new(&tape).unwrap();
        let supercharger = cartridge.supercharger.as_mut().unwrap();
        supercharger.load(9, &tape);
        assert_eq!(supercharger.memory[0], 0);
        supercharger.load(3, &tape);
        assert_eq!(supercharger.memory[0], 1);
    }
}

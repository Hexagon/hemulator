//! Memory map and time
//!
//! | Address | |
//! | --- | --- |
//! | `$000000`-`$3FFFFF` | ROM |
//! | `$800000`, `$800002` | First HuC6270: register number and status, data |
//! | `$800010`, `$800012` | Second HuC6270 |
//! | `$800021`-`$80002D` | HuC6202, a register on every odd address |
//! | `$800041`-`$80004B` | HuC6260 |
//! | `$800061`-`$800073` | Sound generator |
//! | `$800080`, `$800082` | Buttons of the two pads, see [`crate::buttons`] |
//! | `$800090` | EEPROM: bit 0 is the data line and bit 1 the clock |
//! | `$8000C0` | Page of 256 KB that the ROM starts at after the next `RESET` |
//! | `$800100`-`$8001FF` | Data of the first HuC6270, for `MOVEM` |
//! | `$800200`-`$8002FF` | Data of the second HuC6270 |
//! | `$FC0000`-`$FFFFFF` | RAM |
//!
//! An access takes four clocks, and longer if a video chip is not ready. The first video
//! chip interrupts on level 6 and the second one on level 4, both with autovectors.

use emu_core::apu::huc6280_psg::Revision;
use emu_core::apu::Huc6280Psg;
use emu_core::cpu_68000::Bus68000;
use emu_core::eeprom_24c::{Eeprom24c, Kind};
use emu_core::huc6202::Vpc;
use emu_core::huc6260::{Picture, Vce, MASTER_HZ};
use emu_core::huc6270::Vdc;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Clock of the 68000
pub const CPU_HZ: f64 = MASTER_HZ / CPU_CLOCKS as f64;
/// Master clocks for a clock of the processor and one of the sound generator
pub const CPU_CLOCKS: u32 = 2;
const PSG_CLOCKS: u64 = 6;

pub const RAM_START: u32 = 0xFC_0000;
pub const RAM_SIZE: usize = 0x4_0000;
pub const ROM_SIZE: usize = 0x40_0000;
pub const PAGE_SIZE: usize = 0x4_0000;
const EEPROM: Kind = Kind::C65;

/// Interrupt levels of the video chips
const LEVELS: [u8; 2] = [6, 4];

/// Everything but the processor
#[derive(Clone, Serialize, Deserialize)]
pub struct Hardware {
    #[serde(skip)]
    pub rom: Arc<[u8]>,
    /// Where the ROM starts, and where it does after the next reset
    page: u32,
    next_page: u32,
    #[serde(with = "emu_core::serde_state::blob")]
    pub ram: Vec<u8>,
    pub vdcs: [Vdc; 2],
    vpc: Vpc,
    pub vce: Vce,
    #[serde(skip)]
    pub picture: Picture,
    psg: Huc6280Psg,
    /// Clocks that the sound generator has run
    psg_clock: u64,
    pub eeprom: Eeprom24c,
    /// Levels that the program gives the EEPROM: clock and data
    eeprom_lines: [bool; 2],
    /// Buttons that are held, and those that the program sees
    #[serde(skip)]
    pub held: [u16; 2],
    pads: [u16; 2],
    /// Master clocks since the console was turned on
    pub clock: u64,
}

impl Hardware {
    pub fn new(rom: Arc<[u8]>) -> Self {
        Self {
            rom,
            page: 0,
            next_page: 0,
            ram: vec![0; RAM_SIZE],
            vdcs: [Vdc::new(), Vdc::new()],
            vpc: Vpc::default(),
            vce: Vce::new(),
            picture: Picture::default(),
            psg: Self::sound_generator(),
            psg_clock: 0,
            eeprom: Eeprom24c::new(EEPROM),
            eeprom_lines: [true; 2],
            held: [0; 2],
            pads: [0; 2],
            clock: 0,
        }
    }

    fn sound_generator() -> Huc6280Psg {
        Huc6280Psg::new(Revision::HuC6280A, MASTER_HZ / PSG_CLOCKS as f64)
    }

    /// Continue from a state, if it is one of this console.
    pub fn restore(&mut self, state: Self) -> bool {
        if state.ram.len() != RAM_SIZE || !state.eeprom.is_valid(EEPROM) {
            return false;
        }
        let mut picture = std::mem::take(&mut self.picture);
        picture.resume(&state.vce);
        *self = Self {
            rom: self.rom.clone(),
            held: self.held,
            picture,
            ..state
        };
        true
    }

    // --- Time ---

    fn run(&mut self, clocks: u32) {
        self.clock += clocks as u64;
        let vpc = self.vpc;
        let field = self.vce.fields();
        let mix = |x, dots| vpc.choose(x, dots);
        self.vce.run(clocks, &mut self.vdcs, &mut self.picture, mix);
        if self.vce.fields() != field {
            self.pads = self.held;
        }
    }

    /// Let the sound generator catch up.
    fn run_psg(&mut self) {
        let now = self.clock / PSG_CLOCKS;
        self.psg.run((now - self.psg_clock) as u32);
        self.psg_clock = now;
    }

    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        self.run_psg();
        self.psg.take_samples(count)
    }

    // --- Memory ---

    /// Read ROM or RAM.
    fn memory(&self, address: u32) -> Option<u16> {
        let address = address & 0xFF_FFFE;
        let (memory, index) = match address >> 22 {
            0 => (&*self.rom, address + self.page * PAGE_SIZE as u32),
            3 => (&*self.ram, address & (RAM_SIZE as u32 - 1)),
            _ => return None,
        };
        let index = index as usize;
        let bytes = memory.get(index..index + 2);
        Some(bytes.map_or(0xFFFF, |bytes| u16::from_be_bytes([bytes[0], bytes[1]])))
    }

    /// Read without changing anything. The data of the video chips is not shown.
    pub fn peek(&self, address: u32) -> u16 {
        if let Some(val) = self.memory(address) {
            return val;
        }
        if address >> 22 & 3 != 2 {
            return 0xFFFF;
        }
        let register = (address >> 1 & 7) as u8;
        match address & 0x3F0 {
            0x000 | 0x010 if register == 0 => self.vdcs[(address >> 4 & 1) as usize].peek(0) as u16,
            0x020 => self.vpc.read(register) as u16,
            0x040 => self.vce.peek(register) as u16,
            0x080 if register < 2 => self.pads[register as usize],
            0x090 => self.eeprom_line() as u16,
            0x0C0 => self.page as u16,
            _ => 0xFFFF,
        }
    }

    fn eeprom_line(&self) -> bool {
        self.eeprom_lines[1] && self.eeprom.output()
    }

    // --- Chips ---

    /// The video chip at an address, if there is one, and its port
    fn video_at(address: u32) -> Option<(usize, u8)> {
        match address & 0x3F0 {
            0x000 | 0x010 => Some((address as usize >> 4 & 1, address as u8 & 2)),
            0x100..=0x1F0 => Some((0, 2)),
            0x200..=0x2F0 => Some((1, 2)),
            _ => None,
        }
    }

    fn wait_for_video(&mut self, n: usize, port: u8) {
        while self.vdcs[n].must_wait(port) || self.vdcs[n].must_wait(port | 1) {
            self.run(CPU_CLOCKS);
        }
    }

    fn read_chip(&mut self, address: u32) -> u16 {
        if let Some((n, port)) = Self::video_at(address) {
            self.wait_for_video(n, port);
            return self.vdcs[n].read_word(port);
        }
        if address & 0x3F0 == 0x040 {
            return self.vce.read((address >> 1 & 7) as u8) as u16;
        }
        self.peek(address)
    }

    /// Write to a chip. A byte is on both halves of the bus, and `is_low` and `is_high`
    /// tell which half counts.
    fn write_chip(&mut self, address: u32, val: u16, is_high: bool, is_low: bool) {
        if let Some((n, port)) = Self::video_at(address) {
            self.wait_for_video(n, port);
            let [high, low] = val.to_be_bytes();
            if is_low {
                self.vdcs[n].write(port, low);
            }
            if is_high {
                self.vdcs[n].write(port | 1, high);
            }
            return;
        }
        if !is_low {
            return;
        }
        let register = (address >> 1 & 15) as u8;
        let byte = val as u8;
        match address & 0x3E0 {
            0x020 => self.vpc.write(register & 7, byte),
            0x040 => self.vce.write(register & 7, byte),
            0x060 => {
                self.run_psg();
                self.psg.write(register, byte);
            }
            0x080 if register == 8 => {
                self.eeprom_lines = [byte & 2 != 0, byte & 1 != 0];
                let [clock, data] = self.eeprom_lines;
                self.eeprom.set_lines(clock, data);
            }
            0x0C0 if register == 0 => {
                self.next_page = byte as u32 % (ROM_SIZE / PAGE_SIZE) as u32;
            }
            _ => {}
        }
    }

    fn read(&mut self, address: u32) -> u16 {
        self.run(4 * CPU_CLOCKS);
        match self.memory(address) {
            Some(val) => val,
            None if address >> 22 & 3 == 2 => self.read_chip(address & 0xFF_FFFE),
            None => 0xFFFF,
        }
    }

    fn write(&mut self, address: u32, val: u16, is_high: bool, is_low: bool) {
        self.run(4 * CPU_CLOCKS);
        match address >> 22 & 3 {
            2 => self.write_chip(address & 0xFF_FFFE, val, is_high, is_low),
            3 => {
                let index = address as usize & (RAM_SIZE - 2);
                let [high, low] = val.to_be_bytes();
                if is_high {
                    self.ram[index] = high;
                }
                if is_low {
                    self.ram[index + 1] = low;
                }
            }
            _ => {}
        }
    }
}

impl Bus68000 for Hardware {
    fn read_word(&mut self, addr: u32, _function: u8) -> u16 {
        self.read(addr)
    }

    fn read_byte(&mut self, addr: u32, _function: u8) -> u8 {
        self.read(addr).to_be_bytes()[addr as usize & 1]
    }

    fn write_word(&mut self, addr: u32, val: u16, _function: u8) {
        self.write(addr, val, true, true);
    }

    fn write_byte(&mut self, addr: u32, val: u8, _function: u8) {
        self.write(addr, val as u16 * 0x101, addr & 1 == 0, addr & 1 != 0);
    }

    fn idle(&mut self, clocks: u32) {
        self.run(clocks * CPU_CLOCKS);
    }

    fn interrupt_level(&mut self) -> u8 {
        let chips = self.vdcs.iter().zip(LEVELS);
        let asked = chips.filter(|(vdc, _)| vdc.irq()).map(|(_, level)| level);
        asked.max().unwrap_or(0)
    }

    fn reset_devices(&mut self) {
        self.page = self.next_page;
        self.vdcs = [Vdc::new(), Vdc::new()];
        self.vpc = Vpc::default();
        self.run_psg();
        for register in 0..6 {
            self.psg.write(0, register);
            self.psg.write(4, 0);
        }
    }
}

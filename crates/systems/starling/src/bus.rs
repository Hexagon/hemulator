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
//! | `$800080`–`$800086` | Four pads, see [`crate::buttons`] |
//! | `$800090` | EEPROM: bit 0 is the data line and bit 1 the clock |
//! | `$8000C0` | Page of 256 KB that the ROM starts at after the next `RESET` |
//! | `$800100`-`$8001FF` | Data of the first HuC6270, for `MOVEM` |
//! | `$800200`-`$8002FF` | Data of the second HuC6270 |
//! | `$400000`–`$5FFFFF` | Reserved cartridge expansion (open bus) |
//! | `$600000`–`$6003FF` | GSU registers and instruction cache |
//! | `$600400`–`$600416` | Capabilities, mouse, SPC700 I/O |
//! | `$610000`–`$61FFFF` | GSU private RAM |
//! | `$F80000`–`$FFFFFF` | 512 KiB RAM |
//!
//! An access takes four clocks, and longer if a video chip is not ready. The first video
//! chip interrupts on level 6 and the second one on level 4, both with autovectors.

use emu_core::apu::huc6280_psg::Revision;
use emu_core::apu::{AudioChip, Huc6280Psg, Spc700};
use emu_core::cpu_68000::Bus68000;
use emu_core::eeprom_24c::{Eeprom24c, Kind};
use emu_core::huc6202::Vpc;
use emu_core::huc6260::{Picture, Vce, MASTER_HZ};
use emu_core::huc6270::Vdc;
use emu_core::superfx::{GsuRevision, SuperFx};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Clock of the 68000
pub const CPU_HZ: f64 = MASTER_HZ * 2.0 / 3.0;
/// Two master ticks represent three half ticks per CPU cycle.
const CPU_NUM: u32 = 3;
const CPU_DEN: u32 = 2;
pub const CAPABILITIES: u16 = 0x000F; // GSU, SPC700, four pads, mouse
pub const DREAM_ID: u16 = 0xD001;
const GSU_REGS: u32 = 0x600000;
const GSU_RAM: u32 = 0x610000;
const PSG_CLOCKS: u64 = 6;

pub const RAM_START: u32 = 0xF8_0000;
pub const RAM_SIZE: usize = 0x8_0000;
pub const ROM_SIZE: usize = 0x40_0000;
pub const PAGE_SIZE: usize = 0x4_0000;
const EEPROM: Kind = Kind::C65;

/// Interrupt levels of the video chips
const LEVELS: [u8; 2] = [6, 4];

/// Everything but the processor
#[derive(Serialize, Deserialize)]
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
    pub gsu: SuperFx,
    spc: Spc700,
    spc_clock: u64,
    /// Remainder of the exact 1.024 MHz / (236.25 MHz / 11) conversion.
    spc_phase: u64,
    cpu_phase: u32,
    pub cpu_cycles: u64,
    mouse_enabled: bool,
    mouse_pending: [i32; 2],
    mouse_delta: [i16; 2],
    mouse_buttons: u16,
    mouse_latched: u16,
    pub eeprom: Eeprom24c,
    /// Levels that the program gives the EEPROM: clock and data
    eeprom_lines: [bool; 2],
    /// Buttons that are held, and those that the program sees
    #[serde(skip)]
    pub held: [u16; 4],
    pads: [u16; 4],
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
            gsu: SuperFx::new(GsuRevision::Gsu1, Vec::new(), 0x10000),
            spc: Spc700::new(),
            spc_clock: 0,
            spc_phase: 0,
            cpu_phase: 0,
            cpu_cycles: 0,
            mouse_enabled: false,
            mouse_pending: [0; 2],
            mouse_delta: [0; 2],
            mouse_buttons: 0,
            mouse_latched: 0,
            eeprom: Eeprom24c::new(EEPROM),
            eeprom_lines: [true; 2],
            held: [0; 4],
            pads: [0; 4],
            clock: 0,
        }
    }

    fn sound_generator() -> Huc6280Psg {
        Huc6280Psg::new(Revision::HuC6280A, MASTER_HZ / PSG_CLOCKS as f64)
    }

    /// Continue from a state, if it is one of this console.
    pub fn restore(&mut self, state: Self) -> bool {
        if state.ram.len() != RAM_SIZE
            || !state.eeprom.is_valid(EEPROM)
            || state.gsu.ram().len() != 0x10000
            || state.gsu.revision() != GsuRevision::Gsu1
            || state.cpu_phase >= CPU_DEN
            || state.spc_phase >= 236_250_000
            || state.spc_clock > state.clock
            || state.psg_clock > state.clock / PSG_CLOCKS
        {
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

    fn run_cpu(&mut self, cycles: u32) {
        self.cpu_cycles += cycles as u64;
        let ticks = cycles * CPU_NUM + self.cpu_phase;
        self.cpu_phase = ticks % CPU_DEN;
        self.run(ticks / CPU_DEN);
    }

    fn run(&mut self, clocks: u32) {
        self.clock += clocks as u64;
        self.gsu.run(clocks as u64);
        let vpc = self.vpc;
        let field = self.vce.fields();
        let mix = |x, dots| vpc.choose(x, dots);
        self.vce.run(clocks, &mut self.vdcs, &mut self.picture, mix);
        if self.vce.fields() != field {
            self.pads = self.held;
            self.mouse_delta = self.mouse_pending.map(|n| n.clamp(-127, 127) as i16);
            for (pending, sent) in self.mouse_pending.iter_mut().zip(self.mouse_delta) {
                *pending -= sent as i32;
            }
            self.mouse_latched = self.mouse_buttons;
        }
    }

    /// Let the sound generator catch up.
    fn run_psg(&mut self) {
        let now = self.clock / PSG_CLOCKS;
        self.psg.run((now - self.psg_clock) as u32);
        self.psg_clock = now;
    }

    fn run_spc(&mut self) {
        let elapsed = self.clock - self.spc_clock;
        let clocks = elapsed * 11_264_000 + self.spc_phase;
        self.spc_phase = clocks % 236_250_000;
        self.spc_clock = self.clock;
        self.spc.run_cycles((clocks / 236_250_000) as u32);
    }

    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        self.run_psg();
        self.run_spc();
        let mut psg = self.psg.take_samples(count);
        let spc = self.spc.generate_samples(count);
        for (a, b) in psg.iter_mut().zip(spc) {
            // Sum and saturate; quiet legacy PSG output is unchanged.
            *a = (*a as i32 + b as i32).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
        psg
    }

    pub fn uses_mouse(&self) -> bool {
        self.mouse_enabled
    }

    pub fn mouse(&mut self, dx: i32, dy: i32, buttons: u16) {
        if self.mouse_enabled {
            for (pending, delta) in self.mouse_pending.iter_mut().zip([dx, dy]) {
                *pending = pending.saturating_add(delta);
            }
            self.mouse_buttons = buttons & 3;
        }
    }

    // The host can access the GSU's 8-bit register interface and private RAM.
    fn gsu_address(address: u32) -> bool {
        (GSU_REGS..GSU_REGS + 0x400).contains(&address)
            || (GSU_RAM..GSU_RAM + 0x10000).contains(&address)
    }

    fn gsu_read(&mut self, address: u32) -> u8 {
        if address < GSU_RAM {
            self.gsu.read_io((address - GSU_REGS) as u16 + 0x3000)
        } else {
            self.gsu.host_ram_read((address - GSU_RAM) as usize)
        }
    }

    fn gsu_write(&mut self, address: u32, value: u8) {
        if address < GSU_RAM {
            self.gsu
                .write_io((address - GSU_REGS) as u16 + 0x3000, value);
        } else {
            self.gsu.host_ram_write((address - GSU_RAM) as usize, value);
        }
    }

    fn dream_read(&mut self, address: u32) -> u16 {
        match address {
            0x600400 => DREAM_ID,
            0x600402 => CAPABILITIES,
            0x600404 => 0xFFFF, // no cartridge expansion chip
            0x600406 => self.mouse_delta[0] as u16,
            0x600408 => self.mouse_delta[1] as u16,
            0x60040A => self.mouse_latched | ((self.mouse_enabled as u16) << 15),
            0x600410..=0x600416 => {
                self.run_spc();
                self.spc.read_port(((address - 0x600410) / 2) as u8) as u16
            }
            _ => 0xFFFF,
        }
    }

    fn dream_write(&mut self, address: u32, val: u16, low: bool) {
        if !low {
            return;
        }
        match address {
            0x60040A => {
                self.mouse_enabled = val & 1 != 0;
                if !self.mouse_enabled {
                    self.mouse_pending = [0; 2];
                    self.mouse_delta = [0; 2];
                    self.mouse_buttons = 0;
                    self.mouse_latched = 0;
                }
            }
            0x600410..=0x600416 => {
                self.run_spc();
                self.spc
                    .write_port(((address - 0x600410) / 2) as u8, val as u8);
            }
            _ => {}
        }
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
        if (GSU_RAM..GSU_RAM + 0x10000).contains(&address) {
            let offset = (address - GSU_RAM) as usize & !1;
            return u16::from_be_bytes([self.gsu.ram()[offset], self.gsu.ram()[offset + 1]]);
        }
        if address >> 22 & 3 != 2 {
            return match address & !1 {
                0x600400 => DREAM_ID,
                0x600402 => CAPABILITIES,
                _ => 0xFFFF,
            };
        }
        let register = (address >> 1 & 7) as u8;
        match address & 0x3F0 {
            0x000 | 0x010 if register == 0 => self.vdcs[(address >> 4 & 1) as usize].peek(0) as u16,
            0x020 => self.vpc.read(register) as u16,
            0x040 => self.vce.peek(register) as u16,
            0x080 if register < 4 => self.pads[register as usize],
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
            self.run_cpu(1);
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
        self.run_cpu(4);
        let address = address & 0xFF_FFFE;
        if Self::gsu_address(address) {
            return u16::from_be_bytes([self.gsu_read(address), self.gsu_read(address + 1)]);
        }
        if (0x600400..=0x600416).contains(&address) {
            return self.dream_read(address);
        }
        match self.memory(address) {
            Some(val) => val,
            None if address >> 22 & 3 == 2 => self.read_chip(address & 0xFF_FFFE),
            None => 0xFFFF,
        }
    }

    fn write(&mut self, address: u32, val: u16, is_high: bool, is_low: bool) {
        self.run_cpu(4);
        let address = address & 0xFF_FFFE;
        if Self::gsu_address(address) {
            let [high, low] = val.to_be_bytes();
            if is_high {
                self.gsu_write(address, high);
            }
            if is_low {
                self.gsu_write(address + 1, low);
            }
            return;
        }
        if (0x600400..=0x600416).contains(&address) {
            self.dream_write(address, val, is_low);
            return;
        }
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
        if Self::gsu_address(addr & 0xFF_FFFF) {
            self.run_cpu(4);
            return self.gsu_read(addr & 0xFF_FFFF);
        }
        self.read(addr).to_be_bytes()[addr as usize & 1]
    }

    fn write_word(&mut self, addr: u32, val: u16, _function: u8) {
        self.write(addr, val, true, true);
    }

    fn write_byte(&mut self, addr: u32, val: u8, _function: u8) {
        self.write(addr, val as u16 * 0x101, addr & 1 == 0, addr & 1 != 0);
    }

    fn idle(&mut self, clocks: u32) {
        self.run_cpu(clocks);
    }

    fn interrupt_level(&mut self) -> u8 {
        let chips = self.vdcs.iter().zip(LEVELS);
        let asked = chips.filter(|(vdc, _)| vdc.irq()).map(|(_, level)| level);
        asked
            .max()
            .unwrap_or(0)
            .max(if self.gsu.irq_line() { 3 } else { 0 })
    }

    fn reset_devices(&mut self) {
        self.page = self.next_page;
        self.vdcs = [Vdc::new(), Vdc::new()];
        self.vpc = Vpc::default();
        self.run_psg();
        self.run_spc();
        self.spc.reset();
        self.gsu.reset();
        self.mouse_enabled = false;
        self.mouse_pending = [0; 2];
        self.mouse_delta = [0; 2];
        self.mouse_buttons = 0;
        self.mouse_latched = 0;
        for register in 0..6 {
            self.psg.write(0, register);
            self.psg.write(4, 0);
        }
    }
}

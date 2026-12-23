//! Everything around the CPU: memory map, clocks, DMA, interrupts and buttons

use crate::apu::Apu;
use crate::cartridge::{Cartridge, CartridgeState};
use crate::ppu::Ppu;
use crate::serial::Serial;
use crate::timer::Timer;
use crate::Model;
use emu_core::cpu_lr35902::MemoryLr35902;
use emu_core::serde_state::{big_array, blob};
use serde::{Deserialize, Serialize};

const INT_TIMER: u8 = 0x04;
const INT_SERIAL: u8 = 0x08;
const INT_JOYPAD: u8 = 0x10;

/// Machine cycles that the CPU waits while its speed changes
const SPEED_CHANGE_CYCLES: u32 = 0x8000;
/// Interrupts of the PPU in the last dots of a machine cycle are too late for the
/// CPU to notice them in it.
const LATE_DOTS: u32 = 3;
const LATE_DOTS_DOUBLE: u32 = 1;
/// Dots after which the cartridge gets the time
const CARTRIDGE_DOTS: u32 = 64;

/// Copies 160 bytes to OAM, one in every machine cycle.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct OamDma {
    register: u8,
    /// Machine cycles until it starts
    delay: u8,
    /// Upper half of the source, and the next byte
    source: u8,
    position: Option<u8>,
    /// Byte that is on the bus
    byte: u8,
}

/// Copies blocks of 16 bytes to VRAM on the Game Boy Color.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct VramDma {
    source: u16,
    destination: u16,
    /// Blocks left, less one, with 7 bits
    left: u8,
    /// One block is copied in every horizontal blanking.
    is_active: bool,
    /// Blocks to copy before the CPU goes on
    requested: u8,
    /// While the CPU is halted: that began in a horizontal blanking
    halted_in_blank: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Bus {
    pub model: Model,
    /// The functions of the Game Boy Color are in use.
    pub is_color: bool,
    pub ppu: Ppu,
    pub apu: Apu,
    pub timer: Timer,
    pub serial: Serial,
    #[serde(skip)]
    pub cartridge: Option<Cartridge>,

    #[serde(with = "blob")]
    wram: Vec<u8>,
    wram_bank: u8,
    #[serde(with = "big_array")]
    hram: [u8; 127],
    pub interrupt_enable: u8,
    pub interrupt_flags: u8,
    /// Those of them that the CPU notices in the next machine cycle
    late_interrupts: u8,

    /// Pressed buttons: right, left, up, down, A, B, select, start
    buttons: u8,
    /// Bits 4 and 5 of the register for the buttons
    button_select: u8,

    oam_dma: OamDma,
    vram_dma: VramDma,
    is_double_speed: bool,
    is_speed_change_armed: bool,
    /// Registers of the Game Boy Color without a known function
    unknown: [u8; 4],
    infrared: u8,

    #[serde(skip)]
    pub boot_rom: Vec<u8>,
    pub is_boot_rom_mapped: bool,

    /// Dots since the console was turned on
    pub clock: u64,
    /// Dots that the cartridge is behind
    cartridge_dots: u32,
}

impl Bus {
    pub fn new(model: Model) -> Self {
        Self {
            model,
            is_color: model == Model::Cgb,
            ppu: Ppu::new(model),
            apu: Apu::new(model),
            timer: Timer::default(),
            serial: Serial::default(),
            cartridge: None,
            wram: vec![0; 0x8000],
            wram_bank: 0,
            hram: [0; 127],
            interrupt_enable: 0,
            interrupt_flags: 0,
            late_interrupts: 0,
            buttons: 0,
            button_select: 0,
            oam_dma: OamDma {
                register: if model == Model::Cgb { 0 } else { 0xFF },
                ..OamDma::default()
            },
            vram_dma: VramDma {
                left: 0x7F,
                ..VramDma::default()
            },
            is_double_speed: false,
            is_speed_change_armed: false,
            unknown: [0; 4],
            infrared: 0,
            boot_rom: Vec::new(),
            is_boot_rom_mapped: false,
            clock: 0,
            cartridge_dots: 0,
        }
    }

    /// Turn the functions of the Game Boy Color off for a game without them.
    pub fn set_color(&mut self, is_color: bool) {
        self.is_color = is_color;
        self.ppu.is_color = is_color;
        self.ppu.write_register(0xFF6C, !is_color as u8);
    }

    // --- Time ---

    /// Everything but the CPU does a machine cycle.
    #[inline]
    fn cycle(&mut self, is_halted: bool) {
        let before = self.timer.counter;
        if self.timer.tick() {
            self.interrupt_flags |= INT_TIMER;
        }
        self.follow_divider(before);

        if is_halted != self.vram_dma.halted_in_blank.is_some() {
            self.follow_halt();
        }
        // The clock of OAM DMA stops with that of the CPU.
        if !is_halted && (self.oam_dma.delay > 0 || self.oam_dma.position.is_some()) {
            self.run_oam_dma();
        }
        let (dots, late_dots) = if self.is_double_speed {
            (2, LATE_DOTS_DOUBLE)
        } else {
            (4, LATE_DOTS)
        };
        let is_dma_active = self.oam_dma.position.is_some();
        for _ in late_dots..dots {
            self.ppu.tick(is_dma_active);
        }
        self.interrupt_flags |= std::mem::take(&mut self.ppu.interrupts);
        for _ in 0..late_dots {
            self.ppu.tick(is_dma_active);
        }
        self.late_interrupts = std::mem::take(&mut self.ppu.interrupts) & !self.interrupt_flags;
        self.interrupt_flags |= self.late_interrupts;
        if self.ppu.take_hblank() && self.vram_dma.is_active && !is_halted {
            self.vram_dma.requested = 1;
        }
        self.apu.tick(dots);
        self.clock += dots as u64;
        self.cartridge_dots += dots;
        if self.cartridge_dots >= CARTRIDGE_DOTS {
            self.run_cartridge();
        }
    }

    fn run_cartridge(&mut self) {
        let dots = std::mem::take(&mut self.cartridge_dots);
        if let Some(cartridge) = &mut self.cartridge {
            cartridge.run(dots);
        }
    }

    /// Bit of the divider that drives the sequencer of the sound
    fn sequencer_bit(&self) -> u16 {
        if self.is_double_speed {
            0x2000
        } else {
            0x1000
        }
    }

    /// The divider has changed: let the parts know that depend on it.
    #[inline]
    fn follow_divider(&mut self, before: u16) {
        let after = self.timer.counter;
        if self.serial.tick(before, after) {
            self.interrupt_flags |= INT_SERIAL;
        }
        if before & !after & self.sequencer_bit() != 0 {
            self.apu.clock_sequencer();
        }
    }

    // --- DMA ---

    fn run_oam_dma(&mut self) {
        let dma = &mut self.oam_dma;
        if dma.delay > 0 {
            dma.delay -= 1;
            if dma.delay == 0 {
                dma.source = dma.register;
                dma.position = Some(0);
            }
        }
        match dma.position {
            Some(position @ 0..160) => {
                let source = (dma.source as u16) << 8 | position as u16;
                dma.position = Some(position + 1);
                // The registers cannot be a source, so there is RAM instead.
                let source = if source >= 0xE000 {
                    source & 0xDFFF
                } else {
                    source
                };
                let byte = self.read_for_dma(source);
                self.oam_dma.byte = byte;
                self.ppu.oam[position as usize] = byte;
            }
            Some(_) => dma.position = None,
            None => {}
        }
    }

    fn read_for_dma(&self, address: u16) -> u8 {
        match address {
            0x8000..=0x9FFF => self.ppu.read_vram(address),
            _ => self.read_memory(address),
        }
    }

    /// OAM DMA uses the bus with this address.
    fn is_bus_taken(&self, address: u16) -> bool {
        if self.oam_dma.position.is_none() {
            return false;
        }
        let bus = |address: u16| match address {
            0x8000..=0x9FFF => 1,
            0xC000.. if self.model == Model::Cgb => 2,
            _ => 0,
        };
        bus(address) == bus((self.oam_dma.source as u16) << 8)
    }

    /// Copy the blocks that were requested. The CPU waits.
    #[inline]
    fn run_vram_dma(&mut self) {
        if self.vram_dma.requested > 0 {
            self.copy_to_vram();
        }
    }

    fn copy_to_vram(&mut self) {
        self.cycle(false);
        while self.vram_dma.requested > 0 {
            self.vram_dma.requested -= 1;
            for n in 0..16 {
                let source = self.vram_dma.source;
                let byte = match source {
                    0x8000..=0x9FFF | 0xE000.. => 0xFF,
                    _ => self.read_memory(source),
                };
                let destination = self.vram_dma.destination;
                self.ppu.write_vram(0x8000 | destination & 0x1FFF, byte);
                self.vram_dma.source = source.wrapping_add(1);
                self.vram_dma.destination = destination.wrapping_add(1);
                if self.is_double_speed || n & 1 != 0 {
                    self.cycle(false);
                }
            }
            self.vram_dma.left = self.vram_dma.left.wrapping_sub(1) & 0x7F;
            if self.vram_dma.left == 0x7F {
                self.vram_dma.is_active = false;
            }
        }
    }

    /// Nothing is copied while the CPU is halted. A horizontal blanking that began
    /// then and is not over yet makes up for it.
    #[cold]
    fn follow_halt(&mut self) {
        match self.vram_dma.halted_in_blank.take() {
            None => self.vram_dma.halted_in_blank = Some(self.ppu.is_blank()),
            Some(false) if self.vram_dma.is_active && self.ppu.is_blank() => {
                self.vram_dma.requested = 1;
            }
            Some(_) => {}
        }
    }

    fn start_vram_dma(&mut self, val: u8) {
        let dma = &mut self.vram_dma;
        if dma.is_active && val & 0x80 == 0 {
            dma.is_active = false;
            return;
        }
        dma.left = val & 0x7F;
        if val & 0x80 == 0 {
            dma.requested = dma.left + 1;
        } else {
            dma.is_active = true;
            if self.ppu.is_blank() {
                dma.requested = 1;
            }
        }
    }

    // --- Memory ---

    fn wram_index(&self, address: u16) -> usize {
        let offset = address as usize & 0xFFF;
        if address & 0x1000 == 0 {
            offset
        } else {
            (self.wram_bank.max(1) as usize) << 12 | offset
        }
    }

    /// Read ROM and RAM as they are on the bus.
    fn read_memory(&self, address: u16) -> u8 {
        match address {
            0xC000.. => self.wram[self.wram_index(address)],
            _ if self.is_boot_rom_at(address) => self.boot_rom[address as usize],
            _ => match &self.cartridge {
                Some(cartridge) if address < 0x8000 => cartridge.read_rom(address),
                Some(cartridge) => cartridge.read_ram(address),
                None => 0xFF,
            },
        }
    }

    fn is_boot_rom_at(&self, address: u16) -> bool {
        // The header of the cartridge stays visible.
        self.is_boot_rom_mapped
            && (address as usize) < self.boot_rom.len()
            && !(0x100..0x200).contains(&address)
    }

    /// Read without a machine cycle.
    fn access_read(&mut self, address: u16) -> u8 {
        if address < 0xFE00 && self.is_bus_taken(address) {
            return self.oam_dma.byte;
        }
        match address {
            0xFF00.. => self.read_io(address),
            0xFE00.. if self.oam_dma.position.is_some() => 0xFF,
            0xFE00.. => {
                let val = self.ppu.read_oam(address);
                self.ppu.disturb_by_read();
                val
            }
            0x8000..=0x9FFF => self.ppu.read_vram(address),
            0xA000..=0xBFFF => {
                self.run_cartridge();
                self.read_memory(address)
            }
            _ => self.read_memory(address),
        }
    }

    fn access_write(&mut self, address: u16, val: u8) {
        if address < 0xFE00 && self.is_bus_taken(address) {
            return;
        }
        match address {
            0xFF00.. => self.write_io(address, val),
            0xFE00.. if self.oam_dma.position.is_some() => {}
            0xFE00.. => {
                self.ppu.disturb_by_write();
                self.ppu.write_oam(address, val);
            }
            0xC000.. => {
                let index = self.wram_index(address);
                self.wram[index] = val;
            }
            0x8000..=0x9FFF => self.ppu.write_vram(address, val),
            _ => {
                self.run_cartridge();
                if let Some(cartridge) = &mut self.cartridge {
                    if address < 0x8000 {
                        cartridge.write_rom(address, val);
                    } else {
                        cartridge.write_ram(address, val);
                    }
                }
            }
        }
    }

    // --- Registers ---

    fn read_io(&mut self, address: u16) -> u8 {
        let is_cgb = self.model == Model::Cgb;
        match address as u8 {
            0x00 => 0xC0 | self.button_select | self.button_lines(),
            0x01 | 0x02 => self.serial.read(address, self.is_color),
            0x04..=0x07 => self.timer.read(address),
            0x0F => 0xE0 | self.interrupt_flags,
            0x10..=0x3F => self.apu.read(address),
            0x46 => self.oam_dma.register,
            0x40..=0x4B => self.ppu.read_register(address),
            0x80..=0xFE => self.hram[address as usize - 0xFF80],
            0xFF => self.interrupt_enable,
            _ if !is_cgb => 0xFF,
            0x4F | 0x68..=0x6B => self.ppu.read_register(address),
            0x72 => self.unknown[0],
            0x73 => self.unknown[1],
            0x75 => 0x8F | self.unknown[3],
            0x76 | 0x77 => self.apu.read_levels(address),
            _ if !self.is_color => 0xFF,
            0x4D => 0x7E | (self.is_double_speed as u8) << 7 | self.is_speed_change_armed as u8,
            0x55 => (!self.vram_dma.is_active as u8) << 7 | self.vram_dma.left,
            // There is no light, and that reads as one.
            0x56 => 0x3E | self.infrared,
            0x6C => self.ppu.read_register(address),
            0x70 => 0xF8 | self.wram_bank,
            0x74 => self.unknown[2],
            _ => 0xFF,
        }
    }

    fn write_io(&mut self, address: u16, val: u8) {
        match address as u8 {
            0x00 => {
                let before = self.button_lines();
                self.button_select = val & 0x30;
                self.check_buttons(before);
            }
            0x01 | 0x02 => self.serial.write(address, val, self.is_color),
            0x04..=0x07 => {
                let before = self.timer.counter;
                self.timer.write(address, val);
                self.follow_divider(before);
            }
            0x0F => self.interrupt_flags = val & 0x1F,
            0x10..=0x3F => {
                let is_high = self.timer.counter & self.sequencer_bit() != 0;
                self.apu.write(address, val, is_high);
            }
            0x46 => {
                self.oam_dma.register = val;
                self.oam_dma.delay = 2;
            }
            0x40..=0x4B => {
                self.ppu.write_register(address, val);
                self.interrupt_flags |= std::mem::take(&mut self.ppu.interrupts);
            }
            0x50 if val & 1 != 0 => self.is_boot_rom_mapped = false,
            0x80..=0xFE => self.hram[address as usize - 0xFF80] = val,
            0xFF => self.interrupt_enable = val,
            _ if self.model != Model::Cgb => {}
            // Only the boot ROM can choose the mode.
            0x4C if self.is_boot_rom_mapped => {
                let is_color = val & 0x04 == 0;
                self.is_color = is_color;
                self.ppu.is_color = is_color;
            }
            0x6C if self.is_boot_rom_mapped || self.is_color => {
                self.ppu.write_register(address, val)
            }
            0x4F | 0x68..=0x6B => self.ppu.write_register(address, val),
            0x72 => self.unknown[0] = val,
            0x73 => self.unknown[1] = val,
            0x75 => self.unknown[3] = val & 0x70,
            _ if !self.is_color => {}
            0x4D => self.is_speed_change_armed = val & 1 != 0,
            0x51 => self.vram_dma.source = self.vram_dma.source & 0xFF | (val as u16) << 8,
            0x52 => self.vram_dma.source = self.vram_dma.source & 0xFF00 | val as u16 & 0xF0,
            0x53 => {
                self.vram_dma.destination =
                    self.vram_dma.destination & 0xFF | (val as u16 & 0x1F) << 8;
            }
            0x54 => {
                self.vram_dma.destination = self.vram_dma.destination & 0xFF00 | val as u16 & 0xF0;
            }
            0x55 => self.start_vram_dma(val),
            0x56 => self.infrared = val & 0xC1,
            0x70 => self.wram_bank = val & 7,
            0x74 => self.unknown[2] = val,
            _ => {}
        }
    }

    /// Write to a register between $FF00 and $FFFF without a machine cycle.
    pub fn set_register(&mut self, number: u8, val: u8) {
        self.write_io(0xFF00 | number as u16, val);
    }

    // --- Buttons ---

    /// Lines of the chosen buttons. Zero is pressed.
    fn button_lines(&self) -> u8 {
        let mut lines = 0x0F;
        if self.button_select & 0x10 == 0 {
            lines &= !self.buttons;
        }
        if self.button_select & 0x20 == 0 {
            lines &= !(self.buttons >> 4);
        }
        lines & 0x0F
    }

    fn check_buttons(&mut self, before: u8) {
        if before & !self.button_lines() != 0 {
            self.interrupt_flags |= INT_JOYPAD;
        }
    }

    pub fn set_buttons(&mut self, pressed: u8) {
        let before = self.button_lines();
        self.buttons = pressed;
        self.check_buttons(before);
    }

    // --- Inspection ---

    /// Read for a debugger, without any effects. OAM, VRAM and the registers of
    /// the PPU are shown even while the CPU cannot reach them.
    pub fn peek(&self, address: u16) -> u8 {
        match address {
            0x8000..=0x9FFF => self.ppu.peek_vram(address),
            0xFE00..=0xFE9F => self.ppu.oam[address as usize - 0xFE00],
            0xFEA0..=0xFEFF => 0,
            0xFF10..=0xFF3F => self.apu.peek(address),
            0xFF00 => 0xC0 | self.button_select | self.button_lines(),
            0xFF01 | 0xFF02 => self.serial.read(address, self.is_color),
            0xFF04..=0xFF07 => self.timer.read(address),
            0xFF0F => 0xE0 | self.interrupt_flags,
            0xFF40..=0xFF45 | 0xFF47..=0xFF4B | 0xFF4F | 0xFF68..=0xFF6C => {
                self.ppu.read_register(address)
            }
            0xFF46 => self.oam_dma.register,
            0xFF70 if self.is_color => 0xF8 | self.wram_bank,
            0xFF80..=0xFFFE => self.hram[address as usize - 0xFF80],
            0xFFFF => self.interrupt_enable,
            0xFF03..=0xFFFE => 0xFF,
            _ => self.read_memory(address),
        }
    }

    pub fn cartridge_state(&self) -> Option<CartridgeState> {
        self.cartridge.as_ref().map(Cartridge::state)
    }
}

impl MemoryLr35902 for Bus {
    fn read(&mut self, address: u16) -> u8 {
        self.run_vram_dma();
        self.cycle(false);
        self.access_read(address)
    }

    fn write(&mut self, address: u16, val: u8) {
        self.run_vram_dma();
        self.cycle(false);
        self.access_write(address, val);
    }

    fn idle(&mut self) {
        self.run_vram_dma();
        self.cycle(false);
    }

    fn count(&mut self, address: u16) {
        self.idle();
        if address & 0xFF00 == 0xFE00 {
            self.ppu.disturb_by_write();
        }
    }

    fn read_counting(&mut self, address: u16) -> u8 {
        self.idle();
        if address & 0xFF00 == 0xFE00 {
            self.ppu.disturb_by_counting_read();
        }
        self.access_read(address)
    }

    fn enabled_interrupts(&self) -> u8 {
        self.interrupt_enable
    }

    fn requested_interrupts(&self) -> u8 {
        self.interrupt_flags & !self.late_interrupts
    }

    fn acknowledge_interrupt(&mut self, number: u8) {
        self.interrupt_flags &= !(1 << number);
    }

    fn stop(&mut self) -> bool {
        let before = self.timer.counter;
        self.timer.write(0xFF04, 0);
        self.follow_divider(before);
        if !std::mem::take(&mut self.is_speed_change_armed) {
            return false;
        }
        self.is_double_speed = !self.is_double_speed;
        self.ppu.set_double_speed(self.is_double_speed);
        for _ in 0..SPEED_CHANGE_CYCLES {
            self.cycle(true);
        }
        true
    }

    /// Without a clock only the buttons do something.
    fn wait_stopped(&mut self) -> bool {
        self.clock += 4;
        self.apu.tick(4);
        self.button_lines() != 0x0F
    }

    fn read_halted(&mut self, address: u16) -> u8 {
        self.cycle(true);
        self.access_read(address)
    }
}

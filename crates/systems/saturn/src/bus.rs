//! Memory map, DMA, and the timing of everything but the two main CPUs

use crate::backup::Backup;
use crate::bios;
use crate::cdblock::CdBlock;
use crate::scu::{source, Scu, Trigger};
use crate::scu_dsp::{Stop, Transfer};
use crate::smpc::{Action, Smpc};
use crate::sound::Sound;
use crate::vdp1::{self, Vdp1};
use crate::vdp2::{self, Vdp2};
use emu_core::cpu_sh2::{Sh2, Sh2Bus};
use emu_core::options::OptionValue;
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

/// Each of the two main memories
const RAM_SIZE: usize = 0x10_0000;
/// The cartridge in the slot
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemoryCartridge {
    None,
    /// Two halves of 512 KB, 2 MB apart
    Ram1M,
    #[default]
    Ram4M,
}

impl MemoryCartridge {
    const fn size(self) -> usize {
        match self {
            Self::None => 0,
            Self::Ram1M => 0x10_0000,
            Self::Ram4M => 0x40_0000,
        }
    }

    /// What it answers at $04FFFFFF. An empty slot leaves the lines high.
    const fn id(self) -> u8 {
        match self {
            Self::None => 0xFF,
            Self::Ram1M => 0x5A,
            Self::Ram4M => 0x5C,
        }
    }
}

impl OptionValue for MemoryCartridge {
    fn choices() -> Vec<Self> {
        vec![Self::Ram4M, Self::Ram1M, Self::None]
    }

    fn label(self) -> String {
        match self {
            Self::None => "None",
            Self::Ram1M => "RAM, 1 MB",
            Self::Ram4M => "RAM, 4 MB",
        }
        .into()
    }
}
/// The largest ROM cartridge
const MAX_CARTRIDGE_ROM: usize = 0x200_0000;
/// What the header of a cartridge begins with
const CARTRIDGE_HEADER: &[u8] = b"SEGA SEGASATURN ";

/// Bits of an address that the buses see
const ADDRESS_MASK: u32 = 0x07FF_FFFF;

/// Parts of a line in which the chips take turns
const SLICES: u32 = 16;
/// Part in which the horizontal blank begins
const HBLANK_SLICE: u32 = 12;

/// Interrupt levels of the slave CPU, which are wired to the blanking signals
const SLAVE_HBLANK: u8 = 2;
const SLAVE_VBLANK: u8 = 6;

#[derive(Serialize, Deserialize)]
pub struct Hardware {
    /// Without this, [`bios`] does its work.
    #[serde(skip)]
    pub rom: Vec<u8>,
    #[serde(skip)]
    pub has_bios: bool,
    #[serde(with = "blob")]
    low_ram: Vec<u8>,
    #[serde(with = "blob")]
    high_ram: Vec<u8>,
    /// Its size tells the kind.
    #[serde(with = "blob")]
    cartridge: Vec<u8>,
    /// ROM cartridge, which takes the slot from the memory
    #[serde(skip)]
    cartridge_rom: Vec<u8>,
    pub backup: Backup,
    pub scu: Scu,
    pub smpc: Smpc,
    pub cd: CdBlock,
    pub vdp1: Vdp1,
    pub vdp2: Vdp2,
    pub sound: Sound,

    /// The clock is the one for lines of 352 dots.
    fast_clock: bool,
    /// Position in the picture, and the clock when the line began
    line: u32,
    slice: u32,
    line_start: u64,
    in_vblank: bool,
    /// Clock up to which the chips have run
    time: u64,
    /// A picture is complete.
    #[serde(skip)]
    pub picture_done: bool,

    slave_level: u8,
    /// Interrupt lines as last seen
    cd_interrupt: bool,
    sound_interrupt: bool,
    /// Signals to the CPUs: input capture of master and slave
    pub captures: [bool; 2],
    /// A command of the SMPC that needs the CPUs
    #[serde(skip)]
    pub action: Option<Action>,
    /// Word that a DMA transfer has read
    #[serde(skip)]
    dma_word: u16,
}

fn word(memory: &[u8], addr: usize) -> u16 {
    u16::from_be_bytes([memory[addr], memory[addr + 1]])
}

impl Hardware {
    pub fn new(clock: i64) -> Self {
        Self {
            rom: bios::rom(),
            has_bios: false,
            low_ram: vec![0; RAM_SIZE],
            high_ram: vec![0; RAM_SIZE],
            cartridge: vec![0; MemoryCartridge::default().size()],
            cartridge_rom: Vec::new(),
            backup: Backup::new(),
            scu: Scu::new(),
            smpc: Smpc::new(clock),
            cd: CdBlock::new(),
            vdp1: Vdp1::new(),
            vdp2: Vdp2::new(),
            sound: Sound::new(),
            fast_clock: false,
            line: 0,
            slice: 0,
            line_start: 0,
            in_vblank: false,
            time: 0,
            picture_done: false,
            slave_level: 0,
            cd_interrupt: false,
            sound_interrupt: false,
            captures: [false; 2],
            action: None,
            dma_word: 0,
        }
    }

    pub fn memory_cartridge(&self) -> MemoryCartridge {
        let mut kinds = MemoryCartridge::choices().into_iter();
        let kind = kinds.find(|kind| kind.size() == self.cartridge.len());
        kind.unwrap_or(MemoryCartridge::None)
    }

    pub fn insert_memory_cartridge(&mut self, kind: MemoryCartridge) {
        self.cartridge = vec![0; kind.size()];
    }

    /// Put a ROM cartridge in the slot, or take it out if there is no data.
    /// Returns false when the size cannot be that of a cartridge.
    pub fn insert_cartridge_rom(&mut self, data: &[u8]) -> bool {
        if data.len() > MAX_CARTRIDGE_ROM || !data.len().is_multiple_of(2) {
            return false;
        }
        let mut rom = data.to_vec();
        // Copies of the chip itself have the two bytes of each word exchanged
        let is_header = |(a, b): (&[u8], &[u8])| a.len() == 2 && a[0] == b[1] && a[1] == b[0];
        if rom.len() >= CARTRIDGE_HEADER.len()
            && rom.chunks(2).zip(CARTRIDGE_HEADER.chunks(2)).all(is_header)
        {
            rom.as_chunks_mut::<2>()
                .0
                .iter_mut()
                .for_each(|word| word.swap(0, 1));
        }
        // A size between two powers of two: the rest reads as empty
        if !rom.is_empty() {
            rom.resize(rom.len().next_power_of_two(), 0xFF);
        }
        self.cartridge_rom = rom;
        true
    }

    pub fn has_cartridge_rom(&self) -> bool {
        !self.cartridge_rom.is_empty()
    }

    /// Byte of the ROM cartridge, which is repeated in its area
    fn cartridge_rom_byte(&self, addr: usize) -> u8 {
        self.cartridge_rom[addr & (self.cartridge_rom.len() - 1)]
    }

    /// The number at the end of the cartridge area. Only memory has one.
    fn cartridge_id(&self) -> u8 {
        if self.has_cartridge_rom() {
            0xFF
        } else {
            self.memory_cartridge().id()
        }
    }

    /// Place of an address of the cartridge in its memory, if there is one
    #[inline]
    fn cartridge_index(&self, addr: usize) -> Option<usize> {
        if self.has_cartridge_rom() {
            return None;
        }
        const SIZE_1M: usize = MemoryCartridge::Ram1M.size();
        const SIZE_4M: usize = MemoryCartridge::Ram4M.size();
        match self.cartridge.len() {
            SIZE_4M => Some(addr & (SIZE_4M - 1)),
            SIZE_1M => Some((addr & 0x20_0000) >> 2 | addr & 0x7_FFFF),
            _ => None,
        }
    }

    /// Power-on. Disc, cartridge, ROM, backup memory, settings and controllers stay.
    pub fn power_on(&mut self, time: u64) {
        let mut new = Self::new(0);
        new.insert_memory_cartridge(self.memory_cartridge());
        std::mem::swap(&mut new.rom, &mut self.rom);
        std::mem::swap(&mut new.cartridge_rom, &mut self.cartridge_rom);
        std::mem::swap(&mut new.backup, &mut self.backup);
        std::mem::swap(&mut new.smpc, &mut self.smpc);
        std::mem::swap(&mut new.cd, &mut self.cd);
        new.has_bios = self.has_bios;
        new.vdp2.pal = self.vdp2.pal;
        new.line_start = time;
        new.time = time;
        new.smpc.reset();
        new.cd.reset();
        *self = new;
    }

    /// Take over what is not in a save state.
    pub fn keep_media(&mut self, other: &mut Self) {
        self.rom = std::mem::take(&mut other.rom);
        self.cartridge_rom = std::mem::take(&mut other.cartridge_rom);
        self.has_bios = other.has_bios;
        self.cd.keep_disc(&mut other.cd);
        self.backup.modified = true;
    }

    // --- Timing ---

    pub fn clock_hz(&self) -> u32 {
        match (self.vdp2.pal, self.fast_clock) {
            (false, false) => 26_874_100,
            (false, true) => 28_636_360,
            (true, false) => 26_687_500,
            (true, true) => 28_437_500,
        }
    }

    /// Fields per second
    pub fn field_rate(&self) -> f64 {
        let cycles = self.line_cycles() * self.vdp2.lines_per_field() as u64;
        self.clock_hz() as f64 / cycles as f64
    }

    fn line_cycles(&self) -> u64 {
        if self.fast_clock {
            1820
        } else {
            1708
        }
    }

    /// Clock at the end of the current slice
    pub fn slice_end(&self) -> u64 {
        self.line_start + self.line_cycles() * (self.slice as u64 + 1) / SLICES as u64
    }

    /// Change the clock, which resets the video and sound chips and the SCU.
    pub fn change_clock(&mut self, fast: bool) {
        self.line_start = self.time;
        self.slice = 0;
        self.fast_clock = fast;
        self.vdp1.reset();
        self.vdp2.reset();
        self.scu = Scu::new();
        self.sound.reset();
    }

    /// The CPUs have reached the end of the slice: let the other chips follow.
    pub fn finish_slice(&mut self) {
        let end = self.slice_end();
        // The clock change can move it
        let cycles = end.saturating_sub(self.time) as u32;
        self.time = end;
        self.advance(cycles);

        self.slice += 1;
        if self.slice == HBLANK_SLICE {
            self.start_hblank();
        } else if self.slice >= SLICES {
            self.line_start = end;
            self.slice = 0;
            self.start_line();
        }
    }

    fn advance(&mut self, cycles: u32) {
        let clock_hz = self.clock_hz();
        if self.scu.advance(cycles) {
            self.trigger(Trigger::Timer1);
        }
        if self.scu.dsp.running {
            self.run_dsp(cycles / 2);
        }

        self.cd.advance(cycles, clock_hz);
        let active = self.cd.interrupt();
        if active && !self.cd_interrupt {
            self.scu.request(source::CD);
        }
        self.cd_interrupt = active;

        let cd = &mut self.cd;
        self.sound.advance(cycles, clock_hz, || cd.next_audio());
        let active = self.sound.cpu.bus.scsp.main_interrupt();
        if active && !self.sound_interrupt {
            self.scu.request(source::SOUND);
            self.trigger(Trigger::Sound);
        }
        self.sound_interrupt = active;

        match self.smpc.advance(cycles, clock_hz) {
            Some(Action::Interrupt) => self.scu.request(source::SMPC),
            None => {}
            action => self.action = action,
        }
        if self.vdp1.advance(cycles) {
            self.scu.request(source::DRAW_END);
            self.trigger(Trigger::DrawEnd);
        }
    }

    fn start_hblank(&mut self) {
        self.vdp2.set_position(self.line, true);
        let (visible, lines) = (self.vdp2.visible_lines(), self.vdp2.lines_per_field());
        if self.line < visible {
            self.vdp2.draw_line(self.line, &self.vdp1);
            self.vdp1.finish_line();
        } else if self.line == visible {
            let cycles = self.line_cycles() * (lines - 1 - visible) as u64;
            self.vdp1.start_vblank(cycles as u32);
        } else if self.line == lines - 1 {
            // The vertical blank interrupt has ended before the last line, and
            // gives the program some time before the framebuffers change.
            self.vdp1.start_field();
        }
        self.scu.request(source::HBLANK_IN);
        self.slave_level = self.slave_level.max(SLAVE_HBLANK);
        if self.scu.start_hblank() {
            self.trigger(Trigger::Timer0);
        }
        self.trigger(Trigger::HBlankIn);
    }

    fn start_line(&mut self) {
        if self.slave_level == SLAVE_HBLANK {
            self.slave_level = 0;
        }
        self.line += 1;
        if self.line >= self.vdp2.lines_per_field() {
            self.line = 0;
            self.vdp2.start_field();
        }
        if self.line == self.vdp2.lines_per_field() - 1 {
            self.in_vblank = false;
            self.slave_level = 0;
            self.scu.start_picture();
            self.scu.request(source::VBLANK_OUT);
            self.trigger(Trigger::VBlankOut);
        } else if !self.in_vblank && self.line >= self.vdp2.visible_lines() {
            self.in_vblank = true;
            self.picture_done = true;
            self.slave_level = SLAVE_VBLANK;
            self.scu.request(source::VBLANK_IN);
            self.trigger(Trigger::VBlankIn);
        }
        self.vdp2.set_position(self.line, false);
    }

    /// Interrupts for master and slave are waiting.
    pub fn interrupts(&self) -> [bool; 2] {
        [self.scu.level() != 0, self.slave_level != 0]
    }

    // --- DMA ---

    fn trigger(&mut self, trigger: Trigger) {
        let channels = self.scu.triggered(trigger);
        for i in (0..3).filter(|i| channels >> i & 1 != 0) {
            self.run_dma(i);
        }
    }

    /// Move the data of an SCU channel at once. Its end is reported later.
    fn run_dma(&mut self, index: usize) {
        let channel = self.scu.dma[index].clone();
        let (mut source, mut destination) = (channel.source, channel.destination);
        let mut total = 0;
        if channel.mode & 0x100_0000 != 0 {
            // A table with count, destination and source. Bit 31 ends it.
            for _ in 0..0x1_0000 {
                let count = self.read32(destination);
                let to = self.read32(destination.wrapping_add(4));
                let from = self.read32(destination.wrapping_add(8));
                destination = destination.wrapping_add(12);
                let count = dma_count(index, count);
                self.move_data(from & ADDRESS_MASK, to & ADDRESS_MASK, count, channel.step);
                total += count;
                if from >> 31 != 0 {
                    break;
                }
            }
        } else {
            let count = dma_count(index, channel.count);
            (source, destination) = self.move_data(source, destination, count, channel.step);
            total = count;
        }
        let saved = &mut self.scu.dma[index];
        if channel.mode & 0x1_0000 != 0 {
            saved.source = source & ADDRESS_MASK;
        }
        if channel.mode & 0x100 != 0 {
            saved.destination = destination & ADDRESS_MASK;
        }
        // The sound chip is slow, and the others take a word at a time.
        let slow = destination >> 21 == 0x05A0_0000 >> 21 || source >> 21 == 0x05A0_0000 >> 21;
        self.scu
            .finish_dma(index, if slow { total * 13 / 2 } else { total / 2 } + 16);
    }

    /// Returns the addresses after the data.
    fn move_data(&mut self, from: u32, to: u32, count: u32, step: u32) -> (u32, u32) {
        let read_step = step & 0x100 != 0;
        // Steps of 0, 2, 4, 8 to 128 bytes for each word
        let write_step = 1 << (step & 7) & !1;
        let source = |i: u32| from.wrapping_add(if read_step { i } else { i & 2 });
        let mut to = to;
        if is_b_bus(to) {
            for i in (0..count).step_by(2) {
                let val = self.read16(source(i));
                self.write16(to, val);
                to = to.wrapping_add(write_step);
            }
        } else {
            // Longs one after the other, or always to the same place
            let start = to;
            for i in 0..count {
                let val = self.read_dma_byte(source(i & !1), i & 1);
                let offset = if write_step == 0 { i & 3 } else { i };
                self.write8(start.wrapping_add(offset), val);
            }
            if write_step != 0 {
                to = to.wrapping_add(count);
            }
        }
        (from.wrapping_add(if read_step { count } else { 0 }), to)
    }

    /// A byte of a word. The port of the CD block gives the next word with
    /// each access, so the word is read only once.
    fn read_dma_byte(&mut self, addr: u32, byte: u32) -> u8 {
        if is_cd_data(addr) {
            if byte == 0 {
                self.dma_word = self.read16(addr);
            }
            self.dma_word.to_be_bytes()[byte as usize]
        } else {
            self.read8(addr + byte)
        }
    }

    fn run_dsp(&mut self, instructions: u32) {
        self.scu.dsp.add_time(instructions);
        while let Stop::Transfer(transfer) = self.scu.dsp.run() {
            self.move_dsp_data(transfer);
        }
        if std::mem::take(&mut self.scu.dsp.interrupt) {
            self.scu.request(source::DSP_END);
        }
    }

    fn move_dsp_data(&mut self, transfer: Transfer) {
        let mut addr = transfer.address & ADDRESS_MASK;
        let step = transfer.step;
        for i in 0..transfer.count {
            if transfer.from_bus {
                let val = self.read32(addr & !3);
                self.scu.dsp.store(&transfer, i, val);
                addr = addr.wrapping_add(if step == 0 { 0 } else { 4 });
            } else {
                let val = self.scu.dsp.load(&transfer);
                if is_b_bus(addr) {
                    let step = 1 << step & !1;
                    self.write16(addr, (val >> 16) as u16);
                    self.write16(addr.wrapping_add(step), val as u16);
                    addr = addr.wrapping_add(step * 2);
                } else {
                    self.write32(addr & !3, val);
                    addr = addr.wrapping_add([0, 4, 4, 16, 32, 64, 128, 256][step as usize & 7]);
                }
            }
        }
        self.scu.dsp.finish(&transfer, addr);
    }

    // --- Memory for the debugger ---

    /// Read memory without side effects. Registers read as 0.
    pub fn peek(&self, addr: u32) -> u8 {
        let addr = (addr & ADDRESS_MASK) as usize;
        match addr >> 20 {
            0x00 => self.rom[addr & (crate::ROM_SIZE - 1)],
            0x01 if addr & 0x8_0001 == 0x8_0001 => self.backup.read(addr >> 1),
            0x02 => self.low_ram[addr & (RAM_SIZE - 1)],
            0x20..=0x3F if self.has_cartridge_rom() => self.cartridge_rom_byte(addr),
            0x24..=0x27 => self
                .cartridge_index(addr)
                .map_or(0xFF, |index| self.cartridge[index]),
            0x5A => self.sound.cpu.bus.scsp.ram[addr & 0x7_FFFF],
            0x5C if addr & 0x8_0000 == 0 => self.vdp1.vram[addr & (vdp1::VRAM_SIZE - 1)],
            0x5E => self.vdp2.vram[addr & (vdp2::VRAM_SIZE - 1)],
            0x5F if addr & 0x8_0000 == 0 => self.vdp2.cram[addr & (vdp2::CRAM_SIZE - 1)],
            0x60..=0x7F => self.high_ram[addr & (RAM_SIZE - 1)],
            _ => 0,
        }
    }
}

/// Number of bytes, where 0 is the largest one
fn dma_count(channel: usize, count: u32) -> u32 {
    let size = if channel == 0 { 0x10_0000 } else { 0x1000 };
    match count & (size - 1) {
        0 => size,
        count => count,
    }
}

/// Clock cycles to read outside of the fast memory. The SCU always reads 32 bits
/// from the chips behind it.
fn slow_read_time(addr: u32, bytes: u32) -> u32 {
    let (words, longs) = (bytes.div_ceil(2), bytes.div_ceil(4));
    match addr >> 20 {
        0x02 | 0x03 => 7 * words,
        0x00..=0x1F => 8 * words,
        0x58 => 16 * longs,
        0x5A | 0x5B => 48 * longs,
        0x5C | 0x5D => 28 * longs,
        // SCU registers, and the VDP2
        0x5F if addr >> 16 & 15 == 14 => 8,
        _ => 40 * longs,
    }
}

fn slow_write_time(addr: u32, bytes: u32) -> u32 {
    let (words, second) = (bytes.div_ceil(2), (bytes == 4) as u32);
    match addr >> 20 {
        0x02 | 0x03 => 7 * words,
        0x00..=0x1F => 8 * words,
        0x5A | 0x5B => 18 + second * 14,
        0x5C | 0x5D => 10 + second,
        0x5E | 0x5F => 4 + second,
        _ => 8 * words,
    }
}

/// Sound and video chips, which have a bus with 16 bits
fn is_b_bus(addr: u32) -> bool {
    (0x05A0_0000..0x05FC_0000).contains(&addr)
}

fn is_cd_data(addr: u32) -> bool {
    // 0x5818000 and 0x5898000; the registers begin at 0x5890000
    addr >> 20 == 0x58 && addr & 0x7_8000 == 0x1_8000
}

impl Sh2Bus for Hardware {
    #[inline(always)]
    fn fetch(&mut self, addr: u32) -> u16 {
        if addr & 0x0600_0000 == 0x0600_0000 {
            return word(&self.high_ram, addr as usize & (RAM_SIZE - 2));
        }
        self.read16(addr)
    }

    #[inline]
    fn read_time(&self, addr: u32, bytes: u32) -> u32 {
        match addr >> 20 {
            // Synchronous memory reads a line as fast as a word.
            0x60..=0x7F => 7,
            _ => slow_read_time(addr, bytes),
        }
    }

    #[inline]
    fn write_time(&self, addr: u32, bytes: u32) -> u32 {
        match addr >> 20 {
            0x60..=0x7F => 4,
            _ => slow_write_time(addr, bytes),
        }
    }

    fn dma_time(&self, source: u32, destination: u32, bytes: u32) -> u32 {
        let fast = |addr: u32| addr >> 20 >= 0x60;
        let read = if fast(source) {
            6
        } else {
            slow_read_time(source, bytes)
        };
        let write = match destination >> 20 {
            0x60..=0x7F => 3,
            0x5C..=0x5F => 6,
            _ => slow_write_time(destination, bytes),
        };
        read + write
    }

    fn undefined_instruction(&mut self, cpu: &mut Sh2, opcode: u16) -> bool {
        !self.has_bios && bios::call(self, cpu, opcode)
    }

    fn interrupt_level(&mut self, is_slave: bool) -> u8 {
        if is_slave {
            self.slave_level
        } else {
            self.scu.level()
        }
    }

    fn acknowledge_interrupt(&mut self, is_slave: bool, _level: u8) -> Option<u8> {
        if is_slave {
            self.slave_level = 0;
            None
        } else {
            self.scu.acknowledge()
        }
    }

    #[inline]
    fn read8(&mut self, addr: u32) -> u8 {
        let addr = addr & ADDRESS_MASK;
        match addr >> 20 {
            0x60..=0x7F => self.high_ram[addr as usize & (RAM_SIZE - 1)],
            0x02 => self.low_ram[addr as usize & (RAM_SIZE - 1)],
            _ => self.read16(addr & !1).to_be_bytes()[addr as usize & 1],
        }
    }

    #[inline]
    fn read16(&mut self, addr: u32) -> u16 {
        let addr = addr & ADDRESS_MASK & !1;
        let index = addr as usize;
        match addr >> 20 {
            0x60..=0x7F => word(&self.high_ram, index & (RAM_SIZE - 1)),
            0x02 => word(&self.low_ram, index & (RAM_SIZE - 1)),
            0x20..=0x3F if self.has_cartridge_rom() => {
                u16::from_be_bytes([index, index + 1].map(|addr| self.cartridge_rom_byte(addr)))
            }
            0x24..=0x27 => self
                .cartridge_index(index)
                .map_or(0xFFFF, |index| word(&self.cartridge, index)),
            _ => self.read_device(addr),
        }
    }

    #[inline]
    fn read32(&mut self, addr: u32) -> u32 {
        let addr = addr & ADDRESS_MASK & !3;
        let index = addr as usize & (RAM_SIZE - 1);
        let memory = match addr >> 20 {
            0x60..=0x7F => &self.high_ram,
            0x02 => &self.low_ram,
            0x5F if addr >> 16 & 15 == 14 => return self.scu.read_register(addr),
            _ => {
                let high = self.read16(addr) as u32;
                return high << 16 | self.read16(addr + 2) as u32;
            }
        };
        u32::from_be_bytes([
            memory[index],
            memory[index + 1],
            memory[index + 2],
            memory[index + 3],
        ])
    }

    #[inline]
    fn write8(&mut self, addr: u32, val: u8) {
        let addr = addr & ADDRESS_MASK;
        let index = addr as usize;
        match addr >> 20 {
            0x60..=0x7F => self.high_ram[index & (RAM_SIZE - 1)] = val,
            0x02 => self.low_ram[index & (RAM_SIZE - 1)] = val,
            0x24..=0x27 => {
                if let Some(index) = self.cartridge_index(index) {
                    self.cartridge[index] = val;
                }
            }
            0x01 if addr & 0x8_0000 == 0 => {
                if addr & 1 != 0 {
                    self.smpc.write(addr, val);
                }
            }
            0x01 => {
                if addr & 1 != 0 {
                    self.backup.write((index & 0xFFFF) >> 1, val);
                }
            }
            // Only words signal the other CPU
            0x10..=0x1F => {}
            0x5A | 0x5B => self.sound.bus().write8(sound_address(addr), val),
            0x5C if addr & 0x8_0000 == 0 => {
                self.vdp1.vram[index & (vdp1::VRAM_SIZE - 1)] = val;
            }
            0x5E => self.vdp2.vram[index & (vdp2::VRAM_SIZE - 1)] = val,
            0x5F if addr >> 16 & 15 == 8 => self.vdp2.write_register8(addr & 0x1FF, val),
            0x5F if addr >> 16 & 15 == 14 => {
                self.write_scu(addr, (val as u32) << (24 - (addr & 3) * 8));
            }
            _ => {
                // The other byte of the word stays
                let mut bytes = self.read16(addr & !1).to_be_bytes();
                bytes[index & 1] = val;
                self.write16(addr & !1, u16::from_be_bytes(bytes));
            }
        }
    }

    #[inline]
    fn write16(&mut self, addr: u32, val: u16) {
        let addr = addr & ADDRESS_MASK & !1;
        let index = addr as usize;
        let bytes = val.to_be_bytes();
        match addr >> 20 {
            0x60..=0x7F => {
                self.high_ram[index & (RAM_SIZE - 1)..][..2].copy_from_slice(&bytes);
            }
            0x02 => self.low_ram[index & (RAM_SIZE - 1)..][..2].copy_from_slice(&bytes),
            0x24..=0x27 => {
                if let Some(index) = self.cartridge_index(index) {
                    self.cartridge[index..][..2].copy_from_slice(&bytes);
                }
            }
            0x5E => self.vdp2.vram[index & (vdp2::VRAM_SIZE - 1)..][..2].copy_from_slice(&bytes),
            0x5C if addr & 0x8_0000 == 0 => {
                self.vdp1.vram[index & (vdp1::VRAM_SIZE - 1)..][..2].copy_from_slice(&bytes);
            }
            _ => self.write_device(addr, val),
        }
    }

    #[inline]
    fn write32(&mut self, addr: u32, val: u32) {
        let addr = addr & ADDRESS_MASK & !3;
        let index = addr as usize & (RAM_SIZE - 1);
        match addr >> 20 {
            0x60..=0x7F => self.high_ram[index..][..4].copy_from_slice(&val.to_be_bytes()),
            0x02 => self.low_ram[index..][..4].copy_from_slice(&val.to_be_bytes()),
            0x5F if addr >> 16 & 15 == 14 => self.write_scu(addr, val),
            _ => {
                self.write16(addr, (val >> 16) as u16);
                self.write16(addr + 2, val as u16);
            }
        }
    }
}

/// Address for the sound block: its memory, then the SCSP from 1 MB on
fn sound_address(addr: u32) -> u32 {
    // 0x5A00000 and 0x5B00000
    addr & 0x1F_FFFF
}

impl Hardware {
    fn read_device(&mut self, addr: u32) -> u16 {
        match addr >> 20 {
            0x00 => word(&self.rom, addr as usize & (crate::ROM_SIZE - 1)),
            0x01 if addr & 0x8_0000 == 0 => 0xFF00 | self.smpc.read(addr + 1) as u16,
            0x01 => 0xFF00 | self.backup.read((addr as usize & 0xFFFF) >> 1) as u16,
            0x4F if addr >= 0x04FF_FFFE => 0xFF00 | self.cartridge_id() as u16,
            0x58 if is_cd_data(addr) => self.cd.read_data(),
            0x58 => self.cd.read_register(addr),
            0x5A | 0x5B => self.sound.bus().read16(sound_address(addr)),
            0x5C if addr & 0x8_0000 == 0 => {
                word(&self.vdp1.vram, addr as usize & (vdp1::VRAM_SIZE - 1))
            }
            0x5C => self.vdp1.read_framebuffer(addr),
            0x5D => self.vdp1.read_register(addr & 0x1F),
            0x5E => word(&self.vdp2.vram, addr as usize & (vdp2::VRAM_SIZE - 1)),
            0x5F => match addr >> 16 & 15 {
                0..=7 => word(&self.vdp2.cram, addr as usize & (vdp2::CRAM_SIZE - 1)),
                8 => self.vdp2.read_register(addr & 0x1FF),
                14 => (self.scu.read_register(addr & !3) >> (16 - (addr & 2) * 8)) as u16,
                _ => 0,
            },
            0x10..=0x1F => 0,
            // Nothing connected
            _ => 0xFFFF,
        }
    }

    fn write_device(&mut self, addr: u32, val: u16) {
        match addr >> 20 {
            0x01 => self.write8(addr + 1, val as u8),
            // The CPUs signal each other here
            0x10..=0x17 => self.captures[1] = true,
            0x18..=0x1F => self.captures[0] = true,
            0x58 if is_cd_data(addr) => self.cd.write_data(val),
            0x58 => self.cd.write_register(addr, val),
            0x5A | 0x5B => self.sound.bus().write16(sound_address(addr), val),
            0x5C => self.vdp1.write_framebuffer(addr, val),
            0x5D => self.vdp1.write_register(addr & 0x1F, val),
            0x5F => match addr >> 16 & 15 {
                0..=7 => self.vdp2.write_cram16(addr, val),
                8 => self.vdp2.write_register(addr & 0x1FF, val),
                14 => self.write_scu(addr, (val as u32) << (16 - (addr & 2) * 8)),
                _ => {}
            },
            _ => {}
        }
    }

    fn write_scu(&mut self, addr: u32, val: u32) {
        if let Some(channel) = self.scu.write_register(addr, val) {
            self.run_dma(channel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_cartridges() {
        let mut hw = Hardware::new(0);
        hw.insert_memory_cartridge(MemoryCartridge::Ram1M);
        hw.power_on(0);
        assert_eq!(hw.memory_cartridge(), MemoryCartridge::Ram1M);
        assert_eq!(hw.read8(0x24FF_FFFF), 0x5A);
        hw.write16(0x0240_0010, 0x1234);
        hw.write16(0x0260_0010, 0x5678);
        // Each half is repeated
        assert_eq!(hw.read16(0x0248_0010), 0x1234);
        assert_eq!(hw.read16(0x0278_0010), 0x5678);
        assert_eq!(hw.peek(0x0260_0011), 0x78);

        hw.insert_memory_cartridge(MemoryCartridge::None);
        assert_eq!(hw.read8(0x24FF_FFFF), 0xFF);
        hw.write16(0x0240_0010, 0x1234);
        hw.write8(0x0240_0010, 0x12);
        assert_eq!(hw.read16(0x0240_0010), 0xFFFF);
    }

    #[test]
    fn rom_cartridge_takes_the_slot() {
        let mut rom = vec![0; 0x20_0000];
        rom[..16].copy_from_slice(CARTRIDGE_HEADER);
        rom[0x1F_FFFE..].copy_from_slice(&[0x12, 0x34]);
        let mut swapped = rom.clone();
        swapped
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .for_each(|word| word.swap(0, 1));
        let mut hw = Hardware::new(0);
        for image in [&rom, &swapped] {
            assert!(hw.insert_cartridge_rom(image));
            hw.power_on(0);
            assert_eq!(hw.read32(0x2200_0000), 0x5345_4741);
            assert_eq!(hw.read16(0x021F_FFFE), 0x1234);
            // Repeated, also where the memory would be
            assert_eq!(hw.read16(0x025F_FFFE), 0x1234);
            hw.write16(0x025F_FFFE, 0);
            assert_eq!(hw.peek(0x025F_FFFF), 0x34);
            assert_eq!(hw.read8(0x24FF_FFFF), 0xFF);
        }
        assert!(!hw.insert_cartridge_rom(&[0; 3]));
        assert!(hw.insert_cartridge_rom(&[]));
        assert_eq!(hw.read8(0x24FF_FFFF), 0x5C);
    }

    #[test]
    fn memory_map() {
        let mut hw = Hardware::new(0);
        hw.write32(0x2600_0010, 0x1234_5678);
        assert_eq!(hw.read16(0x0610_0012), 0x5678);
        hw.write16(0x0020_0000, 0xABCD);
        assert_eq!(hw.read8(0x0020_0001), 0xCD);
        // Cartridge and its number
        hw.write8(0x0243_2101, 0x99);
        assert_eq!(hw.read16(0x0243_2100), 0x0099);
        assert_eq!(hw.read8(0x24FF_FFFF), 0x5C);
        // Backup memory is on odd addresses
        hw.write8(0x0018_1001, 0x42);
        assert_eq!(hw.read16(0x0018_1000), 0xFF42);
        assert_eq!(hw.peek(0x0018_1001), 0x42);
        // Video and sound memory
        hw.write32(0x05C0_0100, 0x0102_0304);
        assert_eq!(hw.read32(0x25C0_0100), 0x0102_0304);
        hw.write8(0x05A0_0003, 7);
        assert_eq!(hw.sound.bus().read16(2), 7);
        hw.write16(0x05B0_0000 + 0x18, 0x1234);
        assert_eq!(hw.sound.bus().read16(0x10_0018), 0x1234);
        hw.write16(0x05F0_0002, 0x7FFF);
        assert_eq!(hw.read16(0x05F0_0002), 0x7FFF);
        assert_eq!(hw.read32(0x25FE_00C8), 4);
    }

    #[test]
    fn only_words_signal_the_other_cpu() {
        let mut hw = Hardware::new(0);
        hw.write8(0x2100_0000, 0xFF);
        assert_eq!(hw.captures, [false; 2]);
        hw.write16(0x2100_0000, 0xFFFF);
        assert_eq!(hw.captures, [false, true]);
    }

    fn fill(hw: &mut Hardware, addr: u32, count: u32) {
        (0..count).for_each(|i| hw.write8(addr + i, i as u8 + 1));
    }

    #[test]
    fn dma_to_video_memory_with_interrupt() {
        let mut hw = Hardware::new(0);
        fill(&mut hw, 0x0600_1000, 8);
        hw.write32(0x05FE_00A0, 0);
        for (offset, val) in [
            (0x00, 0x0600_1000),
            (0x04, 0x05C0_0000),
            (0x08, 8),
            (0x0C, 0x102), // 4 bytes for each word
            (0x14, 7),
            (0x10, 0x101),
        ] {
            hw.write32(0x25FE_0000 + offset, val);
        }
        assert_eq!(hw.read32(0x05C0_0000), 0x0102_0000);
        assert_eq!(hw.read32(0x05C0_000C), 0x0708_0000);
        assert_ne!(hw.read32(0x05FE_007C), 0);
        assert_eq!(hw.scu.level(), 0);
        hw.finish_slice();
        assert_eq!(hw.read32(0x05FE_007C), 0);
        assert_eq!(hw.scu.acknowledge(), Some(0x4B));
    }

    #[test]
    fn indirect_dma() {
        let mut hw = Hardware::new(0);
        fill(&mut hw, 0x0600_1000, 16);
        let table = [
            (6, 0x0020_0000, 0x0600_1000),
            (4, 0x0020_0010, 0x8600_1008u32),
        ];
        for (i, (count, to, from)) in table.into_iter().enumerate() {
            let entry = 0x0600_2000 + i as u32 * 12;
            hw.write32(entry, count);
            hw.write32(entry + 4, to);
            hw.write32(entry + 8, from);
        }
        hw.write32(0x05FE_0024, 0x0600_2000);
        hw.write32(0x05FE_002C, 0x101);
        hw.write32(0x05FE_0034, 0x100_0007);
        hw.write32(0x05FE_0030, 0x101);
        assert_eq!(hw.read32(0x0020_0000), 0x0102_0304);
        assert_eq!(hw.read32(0x0020_0004), 0x0506_0000);
        assert_eq!(hw.read32(0x0020_0010), 0x090A_0B0C);
    }

    #[test]
    fn dsp_program_moves_data() {
        let mut hw = Hardware::new(0);
        fill(&mut hw, 0x0600_1000, 8);
        hw.write32(0x05FE_0080, 0x8000);
        for op in [
            0x9800_0000 | 0x0600_1000 >> 2, // MVI ...,RA0
            0x9C00_0000 | 0x0020_0000 >> 2, // MVI ...,WA0
            0xC000_8002,                    // DMA D0,MC0,2
            0x0000_1C00,                    // MOV 0,CT0
            0xC000_9002,                    // DMA MC0,D0,2
            0xF800_0000,
        ] {
            hw.write32(0x05FE_0084, op);
        }
        hw.write32(0x05FE_00A0, 0);
        hw.write32(0x05FE_0080, 0x1_8000);
        hw.finish_slice();
        assert_eq!(hw.read32(0x0020_0000), 0x0102_0304);
        assert_eq!(hw.read32(0x0020_0004), 0x0506_0708);
        assert_eq!(hw.scu.acknowledge(), Some(0x45));
    }

    #[test]
    fn picture_timing() {
        let mut hw = Hardware::new(0);
        hw.write32(0x05FE_00A0, 0xFFFE);
        let mut start = None;
        for _ in 0..263 * SLICES * 2 {
            hw.finish_slice();
            if std::mem::take(&mut hw.picture_done) {
                assert_eq!(hw.scu.acknowledge(), Some(0x40));
                if let Some(start) = start {
                    assert_eq!(hw.time - start, 263 * 1708);
                    return;
                }
                start = Some(hw.time);
            }
        }
        panic!("no second picture");
    }
}

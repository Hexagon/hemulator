//! Memory slots and I/O ports
//!
//! The address space has four pages of 16 KB. Port A of the PPI selects one of
//! four slots for each page, and a slot can be expanded to four slots of its own,
//! selected with a register at FFFFh.
//!
//! | Slot | MSX | MSX2 |
//! |------|-----|------|
//! | 0 | BIOS | BIOS |
//! | 1 | Cartridge | Cartridge |
//! | 2 | Second cartridge | Second cartridge |
//! | 3 | 64 KB RAM | 3-0 second BIOS, 3-2 512 KB RAM with a mapper |
//!
//! With disk drives or zerobas the slot 3 of the MSX is expanded too: 3-0 RAM, 3-2 the
//! rest of BASIC. The disk interface is in 3-1 of both.
//!
//! | Port | Device |
//! |------|--------|
//! | 7Ch-7Dh | MSX-MUSIC, in a cartridge |
//! | 90h-91h | Printer |
//! | 98h-9Bh | VDP |
//! | A0h-A2h | PSG, and the joysticks behind it |
//! | A8h-ABh | PPI: slots, keyboard, cassette, key click |
//! | B4h-B5h | MSX2: clock |
//! | FCh-FFh | MSX2: banks of the RAM |

use crate::bios::{Bios, PAGE};
use crate::cartridge::{Cartridge, Mapper, State as CartridgeState};
use crate::disk::DiskInterface;
use crate::keyboard::KEYS;
use crate::mouse::Mouse;
use crate::system::CLOCK_RAM_SIZE;
use crate::video::Video;
use crate::{Model, Region};
use emu_core::apu::sampler::{Sampler, SAMPLE_HZ};
use emu_core::apu::{Ay38910, AyPort, AyVariant};
use emu_core::cassette::{Cassette, TapeDeck};
use emu_core::cpu_z80::MemoryZ80;
use emu_core::key_matrix::KeyMatrix;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::media::SaveFile;
use emu_core::parallel_port::{HostLines, ParallelDevice};
use emu_core::ppi_8255::{Port, Ppi8255};
use emu_core::printer::Printer;
use emu_core::rtc_mc146818::RtcDateTime;
use emu_core::rtc_rp5c01::Rp5c01;
use serde::de::Error;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// CPU clock
pub const CPU_HZ: f64 = 3_579_545.0;

/// Lines of a joystick, see [`Bus::joysticks`]
pub mod buttons {
    pub const UP: u8 = 0x01;
    pub const DOWN: u8 = 0x02;
    pub const LEFT: u8 = 0x04;
    pub const RIGHT: u8 = 0x08;
    pub const TRIGGER_A: u8 = 0x10;
    pub const TRIGGER_B: u8 = 0x20;
}

// Output levels, relative to each other as on a machine with an SCC cartridge
const PSG_LEVEL: f32 = 0.5;
const CARTRIDGE_LEVEL: f32 = 0.22;
const MUSIC_LEVEL: f32 = 0.29;
const CLICK_LEVEL: f32 = 0.2;

/// Bits of the PPI port C
const KEYBOARD_ROW: u8 = 0x0F;
/// Low: the motor of the recorder runs
const MOTOR_OFF: u8 = 0x10;
const TAPE_OUT: u8 = 0x20;
const CLICK: u8 = 0x80;

/// Port 90h, written: low while the byte on the data lines is valid
const PRINTER_STROBE: u8 = 0x01;
/// Port 90h, read: high while the printer cannot take a byte
const PRINTER_BUSY: u8 = 0x02;

/// Signal from the tape in port A of the PSG
const TAPE_IN: u8 = 0x80;
/// Length of a CPU cycle
const CYCLE_US: f64 = 1e6 / CPU_HZ;

/// What a page of the address space shows
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Nothing,
    MainRom,
    SubRom,
    Cartridge(usize),
    Disk,
    Ram,
}

#[derive(Serialize, Deserialize)]
struct Ram(#[serde(with = "emu_core::serde_state::blob")] Vec<u8>);

/// The latches of the ports 90h and 91h
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct PrinterLines {
    data: u8,
    strobe: bool,
}

/// Everything around the CPU
pub struct Bus {
    model: Model,
    pub bios: Bios,
    pub cartridges: [Option<Cartridge>; 2],
    pub disk: DiskInterface,
    ram: Ram,
    /// Bank of the RAM in each page
    ram_banks: [u8; 4],
    /// Expanded slot of slot 3, for each page
    subslots: u8,
    /// The result of the slot registers
    pages: [Device; 4],

    pub video: Video,
    ppi: Ppi8255,
    psg: Ay38910,
    psg_register: u8,
    pub deck: TapeDeck,
    /// Cycle that the tape has been moved until
    tape_time: u64,
    clock: Option<Rp5c01>,
    /// Where the RAM of the clock is kept
    pub clock_file: SaveFile,
    clock_register: u8,
    /// Cycle that the clock has been run until
    clock_time: u64,
    host_time: fn() -> RtcDateTime,

    pub printer: Printer,
    /// What the program has put on the cable to the printer
    printer_lines: PrinterLines,
    /// Cycle that the printer has been run until
    printer_time: u64,

    sampler: Sampler,
    /// Cycle that the sound has been computed until
    sound_time: u64,

    pub keyboard: KeyMatrix,
    /// Pressed buttons (see [`buttons`]), active high
    pub joysticks: [u8; 2],
    /// Port that a mouse is in, in place of a joystick, and the mouse
    pub mouse: Option<(usize, Mouse)>,
    /// CPU cycles since the reset
    pub now: u64,
}

impl Bus {
    pub fn new(model: Model, region: Region, host_time: fn() -> RtcDateTime) -> Self {
        let mut bus = Self {
            model,
            bios: Bios::new(model, region),
            cartridges: [None, None],
            disk: DiskInterface::default(),
            ram: Ram(vec![0; model.ram_size()]),
            ram_banks: [0; 4],
            subslots: 0,
            pages: [Device::Nothing; 4],
            video: Video::new(model),
            ppi: Ppi8255::new(),
            psg: Ay38910::new(model.psg(), 16),
            psg_register: 0,
            deck: TapeDeck::default(),
            tape_time: 0,
            clock: None,
            clock_file: SaveFile::default(),
            clock_register: 0,
            clock_time: 0,
            host_time,
            printer: Printer::new(),
            printer_lines: PrinterLines::default(),
            printer_time: 0,
            sampler: Sampler::default(),
            sound_time: 0,
            keyboard: KeyMatrix::new(&KEYS),
            joysticks: [0; 2],
            mouse: None,
            now: 0,
        };
        bus.reset();
        bus
    }

    /// Switch the power off and on
    pub fn reset(&mut self) {
        self.ram.0.fill(0);
        self.ram_banks = [3, 2, 1, 0];
        self.subslots = 0;
        for cartridge in self.cartridges.iter_mut().flatten() {
            cartridge.reset();
        }
        self.disk.reset();
        self.video.reset(self.bios.is_50_hz());
        self.ppi = Ppi8255::new();
        self.psg.reset();
        self.psg_register = 0;
        self.finish_recording();
        self.deck.reset();
        if let Some(tape) = self.deck.tape_mut() {
            tape.rewind();
        }
        self.tape_time = 0;
        if self.model == Model::Msx2 {
            // A battery keeps the RAM of the clock
            let mut clock = Rp5c01::new((self.host_time)(), 1980);
            if let Some(old) = &self.clock {
                clock.set_ram(&old.ram());
            }
            self.clock = Some(clock);
        }
        self.clock_register = 0;
        self.clock_time = 0;
        // The printer has its own power switch, and what it has printed stays
        self.run_printer();
        self.printer.finish_document();
        self.printer_lines = PrinterLines::default();
        self.printer_time = 0;
        self.sampler = Sampler::default();
        self.sound_time = 0;
        self.now = 0;
        if let Some((_, mouse)) = &mut self.mouse {
            *mouse = Mouse::default();
        }
        self.update_pages();
    }

    /// Let CPU cycles pass
    #[inline]
    pub fn advance(&mut self, cycles: u32) {
        self.now += cycles as u64;
        self.video.advance(cycles);
    }

    // ── Memory ────────────────────────────────────────────────────────────────

    /// Selected slot for each page. Resistors pull the lines to 0 as long as the
    /// port is an input.
    fn slots(&self) -> u8 {
        self.ppi.level(Port::A, 0)
    }

    fn update_pages(&mut self) {
        let (slots, subslots) = (self.slots(), self.subslots);
        self.pages = std::array::from_fn(|page| {
            let slot = slots >> (page * 2) & 3;
            let subslot = subslots >> (page * 2) & 3;
            let has_disk = self.disk.is_connected() && matches!(page, 1 | 2);
            let disk = if has_disk {
                Device::Disk
            } else {
                Device::Nothing
            };
            match (slot, self.model) {
                (0, _) => Device::MainRom,
                (1 | 2, _) => Device::Cartridge(slot as usize - 1),
                (_, Model::Msx) if !self.is_expanded() => Device::Ram,
                (_, Model::Msx) => match subslot {
                    0 => Device::Ram,
                    1 => disk,
                    2 => Device::SubRom,
                    _ => Device::Nothing,
                },
                (_, Model::Msx2) => match subslot {
                    0 => Device::SubRom,
                    1 => disk,
                    2 => Device::Ram,
                    _ => Device::Nothing,
                },
            }
        });
    }

    /// What is selected in each page of the address space
    pub fn pages(&self) -> [Device; 4] {
        self.pages
    }

    /// Slot 3 is four slots
    fn is_expanded(&self) -> bool {
        self.model == Model::Msx2 || self.bios.has_zerobas() || self.disk.is_connected()
    }

    /// The register at FFFFh is that of the slot in the last page
    fn has_subslot_register(&self) -> bool {
        self.is_expanded() && self.slots() >> 6 == 3
    }

    #[inline]
    fn ram_address(&self, address: u16) -> usize {
        let bank = self.ram_banks[address as usize / PAGE] as usize;
        (bank * PAGE + address as usize % PAGE) % self.ram.0.len()
    }

    fn read_rom(&self, address: u16) -> u8 {
        let address = address as usize;
        let byte = self.bios.main.get(address);
        byte.or_else(|| self.bios.logo.get(address.wrapping_sub(2 * PAGE)))
            .copied()
            .unwrap_or(0xFF)
    }

    /// What the CPU would read, without the effects of reading
    pub fn peek(&self, address: u16) -> u8 {
        if address == 0xFFFF && self.has_subslot_register() {
            return !self.subslots;
        }
        match self.pages[address as usize / PAGE] {
            Device::Nothing => 0xFF,
            Device::MainRom => self.read_rom(address),
            Device::SubRom => self.bios.sub.get(address as usize).copied().unwrap_or(0xFF),
            Device::Ram => self.ram.0[self.ram_address(address)],
            Device::Disk => self.disk.peek(address),
            Device::Cartridge(slot) => match &self.cartridges[slot] {
                Some(cartridge) => cartridge.peek(address),
                None => 0xFF,
            },
        }
    }

    // ── I/O ───────────────────────────────────────────────────────────────────

    /// Port A of the PSG: the joystick that port B selects
    fn read_joystick(&self) -> u8 {
        let output = self.psg.port_latch(AyPort::B);
        let port = (output >> 6 & 1) as usize;
        // Pins 6 and 7 are also outputs, which can hold the lines low
        let triggers = output >> (2 * port) & 3;
        let outputs = 0x0F | triggers << 4;
        // Bit 6: the keyboard has the JIS layout
        let tape = self.deck.tape().is_none_or(Cassette::level);
        let other = 0x40 | if tape { TAPE_IN } else { 0 };
        if let Some((_, mouse)) = self.mouse.as_ref().filter(|(at, _)| *at == port) {
            return mouse.lines() & outputs | other;
        }
        // The buttons connect their lines to pin 8, which has to be low
        let is_enabled = output & 0x10 << port == 0;
        let pressed = if is_enabled { self.joysticks[port] } else { 0 };
        !pressed & outputs | other
    }

    // ── Cassette recorder ─────────────────────────────────────────────────────

    /// The motor of the recorder runs, and PLAY or REC is down by itself
    pub fn is_motor_on(&self) -> bool {
        self.ppi.output(Port::C) & MOTOR_OFF == 0
    }

    /// Move the tape until now
    fn run_tape(&mut self) {
        let cycles = self.now - self.tape_time;
        self.tape_time = self.now;
        if self.is_motor_on() {
            if let Some(tape) = self.deck.tape_mut() {
                tape.advance(cycles as f64 * CYCLE_US);
            }
        }
    }

    fn finish_recording(&mut self) {
        self.deck.finish_recording(CYCLE_US, true);
    }

    fn update_tape_lines(&mut self) {
        let is_motor_on = self.is_motor_on();
        let level = self.ppi.output(Port::C) & TAPE_OUT != 0;
        self.deck.write(level, self.now, is_motor_on);
        if !is_motor_on {
            self.finish_recording();
        }
    }

    fn write_ppi(&mut self, port: u8, value: u8) {
        self.run_sound();
        self.run_tape();
        self.ppi.write(port & 3, value);
        self.update_tape_lines();
        self.update_pages();
    }

    fn read_ppi(&mut self, port: u8) -> u8 {
        match port & 3 {
            0 => self.slots(),
            1 => {
                let row = self.ppi.output(Port::C) & KEYBOARD_ROW;
                self.ppi.read(Port::B, !self.keyboard.row(row) as u8)
            }
            2 => self.ppi.output(Port::C),
            _ => 0xFF, // the control register cannot be read
        }
    }

    /// Let the disk drives run until now
    pub fn run_disk(&mut self) {
        if self.disk.is_connected() {
            self.disk.run((self.now as f64 * CYCLE_US * 1000.0) as u64);
        }
    }

    /// Let the printer work until now
    pub fn run_printer(&mut self) {
        let ns = |cycles: u64| (cycles as f64 * CYCLE_US * 1000.0) as u64;
        self.printer.advance(ns(self.now) - ns(self.printer_time));
        self.printer_time = self.now;
    }

    fn update_printer_lines(&mut self) {
        self.run_printer();
        self.printer.host_lines(HostLines {
            data: self.printer_lines.data,
            strobe: self.printer_lines.strobe,
            ..Default::default()
        });
    }

    pub fn clock_ram(&self) -> Option<[u8; CLOCK_RAM_SIZE]> {
        self.clock.as_ref().map(Rp5c01::ram)
    }

    /// Fill the RAM of the clock from a file, and keep it there
    pub fn attach_clock_ram(&mut self, data: &[u8]) {
        if let Some(clock) = &mut self.clock {
            let mut ram = clock.ram();
            // Only the lower half of a byte exists
            let data: Vec<u8> = data.iter().map(|value| value & 0x0F).collect();
            self.clock_file.attach(&mut ram, &data);
            clock.set_ram(&ram);
        }
    }

    /// The RAM of the clock, if the file does not have it
    pub fn unsaved_clock_ram(&self) -> Option<Vec<u8>> {
        let ram = self.clock_ram()?;
        self.clock_file.is_outdated(&ram).then(|| ram.to_vec())
    }

    pub fn mark_clock_ram_saved(&mut self) {
        if let Some(ram) = self.clock_ram() {
            self.clock_file.mark_saved(&ram);
        }
    }

    fn clock(&mut self) -> Option<&mut Rp5c01> {
        let clock = self.clock.as_mut()?;
        let cycles = self.now - self.clock_time;
        // Whole microseconds, so nothing gets lost
        let micros = (cycles as f64 * 1e6 / CPU_HZ) as u64;
        self.clock_time += (micros as f64 * CPU_HZ / 1e6) as u64;
        clock.advance(micros * 1000);
        Some(clock)
    }

    // ── Sound ─────────────────────────────────────────────────────────────────

    /// Compute the sound until now, before something changes it
    fn run_sound(&mut self) {
        let cycles = (self.now - self.sound_time) as u32;
        self.sound_time = self.now;
        self.run_sound_for(cycles);
    }

    fn run_sound_for(&mut self, mut cycles: u32) {
        let click = self.ppi.output(Port::C) & CLICK != 0;
        while cycles > 0 {
            let part = self.sampler.clocks_left().min(cycles);
            if part == 0 {
                self.sampler.finish_sample(CPU_HZ / SAMPLE_HZ);
                continue;
            }
            let mut sum = self.psg.run(part) * PSG_LEVEL;
            for cartridge in self.cartridges.iter_mut().flatten() {
                let level = match cartridge.mapper() {
                    Mapper::FmPac => MUSIC_LEVEL,
                    _ => CARTRIDGE_LEVEL,
                };
                sum += cartridge.run_sound(part) * level;
            }
            if click {
                sum += CLICK_LEVEL * part as f32;
            }
            self.sampler.add_sum(sum, part);
            cycles -= part;
        }
    }

    /// Samples at 44.1 kHz
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        self.run_sound();
        while self.sampler.len() < count {
            self.run_sound_for(self.sampler.clocks_left() + 1);
        }
        self.sampler.take(count)
    }

    // ── State ─────────────────────────────────────────────────────────────────

    pub fn state(&self) -> Value {
        let cartridges = self.cartridges.each_ref();
        json!({
            "ram": self.ram,
            "ram_banks": self.ram_banks,
            "subslots": self.subslots,
            "cartridges": cartridges.map(|c| c.as_ref().map(|c| c.state())),
            "disk": self.disk.is_connected().then(|| self.disk.state()),
            "video": self.video.state(),
            "ppi": self.ppi,
            "psg": self.psg,
            "psg_register": self.psg_register,
            "deck": self.deck,
            "tape_position": self.deck.tape().map(Cassette::position),
            "tape_time": self.tape_time,
            "mouse": self.mouse,
            "clock": self.clock,
            "clock_register": self.clock_register,
            "clock_time": self.clock_time,
            "printer": self.printer,
            "printer_lines": self.printer_lines,
            "printer_time": self.printer_time,
            "sampler": self.sampler,
            "sound_time": self.sound_time,
            "now": self.now,
        })
    }

    pub fn set_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        let ram = Ram::deserialize(&state["ram"])?;
        if ram.0.len() != self.ram.0.len() {
            return Err(Error::custom("the RAM has another size"));
        }
        let saved = <[Option<CartridgeState>; 2]>::deserialize(&state["cartridges"])?;
        let disk = Option::deserialize(&state["disk"])?;
        let ppi = Deserialize::deserialize(&state["ppi"])?;
        let psg = Deserialize::deserialize(&state["psg"])?;
        let clock = Option::<Rp5c01>::deserialize(&state["clock"])?;
        let mouse = Option::<(usize, Mouse)>::deserialize(&state["mouse"])?;
        let sampler = Deserialize::deserialize(&state["sampler"])?;
        let mut deck = TapeDeck::deserialize(&state["deck"])?;
        // Not in states of version 0.0.47 and older
        let printer = Option::<Printer>::deserialize(&state["printer"])?;
        let printer_lines = Option::<PrinterLines>::deserialize(&state["printer_lines"])?;
        let printer_time = Option::<u64>::deserialize(&state["printer_time"])?;
        let tape_position = Option::deserialize(&state["tape_position"])?;
        let number = |name: &str| u64::deserialize(&state[name]);
        let (now, clock_time) = (number("now")?, number("clock_time")?);
        let (sound_time, tape_time) = (number("sound_time")?, number("tape_time")?);
        let printer_time = printer_time.unwrap_or(now);
        if clock_time > now
            || printer_time > now
            || tape_time > now
            || sound_time > now
            || now - sound_time > CPU_HZ as u64
        {
            return Err(Error::custom("the times are impossible"));
        }
        for (cartridge, saved) in self.cartridges.iter_mut().zip(saved) {
            match (cartridge, saved) {
                (Some(cartridge), Some(saved)) => {
                    cartridge.restore(saved).map_err(Error::custom)?;
                }
                (None, None) => {}
                _ => return Err(Error::custom("another cartridge was inserted")),
            }
        }
        self.video.set_state(&state["video"])?;
        // What is on paper stays there
        let documents = self.printer.take_documents();
        self.printer = printer.unwrap_or_default();
        self.printer.add_documents(documents);
        self.printer_lines = printer_lines.unwrap_or_default();
        self.printer_time = printer_time;
        if let Some(disk) = disk {
            self.disk.restore(disk);
        }
        self.ram = ram;
        self.ram_banks = Deserialize::deserialize(&state["ram_banks"])?;
        self.subslots = Deserialize::deserialize(&state["subslots"])?;
        self.ppi = ppi;
        self.psg.restore(psg);
        self.psg_register = Deserialize::deserialize(&state["psg_register"])?;
        deck.take_tape(&mut self.deck);
        self.deck = deck;
        if let (Some(tape), Some(position)) = (self.deck.tape_mut(), tape_position) {
            tape.set_position(position);
        }
        self.tape_time = tape_time;
        if let (Some((_, mouse)), Some((_, saved))) = (&mut self.mouse, mouse) {
            *mouse = saved;
        }
        if let (Some(chip), Some(clock)) = (&mut self.clock, clock) {
            chip.restore(clock);
        }
        self.clock_register = Deserialize::deserialize(&state["clock_register"])?;
        self.clock_time = clock_time;
        self.sampler = sampler;
        self.sound_time = sound_time;
        self.now = now;
        self.update_pages();
        Ok(())
    }
}

impl MemoryZ80 for Bus {
    fn read(&mut self, address: u16) -> u8 {
        match self.pages[address as usize / PAGE] {
            Device::Cartridge(slot) => match &mut self.cartridges[slot] {
                Some(cartridge) => cartridge.read(address),
                None => 0xFF,
            },
            Device::Disk if self.disk.is_register(address) => {
                self.run_disk();
                self.disk.read(address)
            }
            _ => self.peek(address),
        }
    }

    fn write(&mut self, address: u16, value: u8) {
        if address == 0xFFFF && self.has_subslot_register() {
            self.subslots = value;
            self.update_pages();
            return;
        }
        match self.pages[address as usize / PAGE] {
            Device::Ram => {
                let at = self.ram_address(address);
                self.ram.0[at] = value;
            }
            Device::Cartridge(slot) => {
                let changes_sound = |c: &Cartridge| c.is_sound(address);
                if self.cartridges[slot].as_ref().is_some_and(changes_sound) {
                    self.run_sound();
                }
                if let Some(cartridge) = &mut self.cartridges[slot] {
                    cartridge.write(address, value);
                }
            }
            Device::Disk if self.disk.is_register(address) => {
                self.run_disk();
                self.disk.write(address, value);
            }
            _ => {}
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
        // Only the lower address lines are connected
        let port = port as u8;
        match port {
            0x90 => {
                self.run_printer();
                match self.printer.lines().busy {
                    true => 0xFF,
                    false => !PRINTER_BUSY,
                }
            }
            0x98..=0x9B => self.video.read(port),
            0xA2 => {
                self.run_tape();
                let joystick = self.read_joystick();
                self.psg.read(self.psg_register, [joystick, 0xFF])
            }
            0xA8..=0xAB => self.read_ppi(port),
            0xB5 if self.model == Model::Msx2 => {
                let register = self.clock_register;
                self.clock()
                    .map_or(0xFF, |clock| clock.read(register) | 0xF0)
            }
            0xFC..=0xFF if self.model == Model::Msx2 => {
                // Bits that the mapper does not have are high
                let unused = !(self.ram.0.len() / PAGE - 1) as u8;
                self.ram_banks[port as usize & 3] | unused
            }
            _ => {
                log(LogCategory::Bus, LogLevel::Debug, || {
                    format!("MSX: Read from unmapped port ${port:02X}")
                });
                0xFF
            }
        }
    }

    fn io_write(&mut self, port: u16, value: u8) {
        // Only the lower address lines are connected
        let port = port as u8;
        match port {
            0x7C | 0x7D => {
                self.run_sound();
                for cartridge in self.cartridges.iter_mut().flatten() {
                    cartridge.write_music_port(port, value);
                }
            }
            0x90 => {
                self.printer_lines.strobe = value & PRINTER_STROBE == 0;
                self.update_printer_lines();
            }
            0x91 => {
                self.printer_lines.data = value;
                self.update_printer_lines();
            }
            0x98..=0x9B => self.video.write(port, value),
            0xA0 => self.psg_register = value & 0x0F,
            0xA1 => {
                self.run_sound();
                // The directions of the ports are fixed: other settings can
                // damage a real machine
                let value = match self.psg_register {
                    7 => value & 0x3F | 0x80,
                    _ => value,
                };
                self.psg.write(self.psg_register, value);
                if let Some((port, mouse)) = &mut self.mouse {
                    let output = self.psg.port_latch(AyPort::B);
                    mouse.set_strobe(output & 0x10 << *port != 0, self.now);
                }
            }
            0xA8..=0xAB => self.write_ppi(port, value),
            0xB4 => self.clock_register = value & 0x0F,
            0xB5 => {
                let register = self.clock_register;
                if let Some(clock) = self.clock() {
                    clock.write(register, value);
                }
            }
            0xFC..=0xFF => self.ram_banks[port as usize & 3] = value,
            _ => log(LogCategory::Bus, LogLevel::Debug, || {
                format!("MSX: Write ${value:02X} to unmapped port ${port:02X}")
            }),
        }
    }
}

impl Model {
    fn ram_size(self) -> usize {
        match self {
            Self::Msx => 0x1_0000,
            Self::Msx2 => 0x8_0000,
        }
    }

    fn psg(self) -> AyVariant {
        match self {
            Self::Msx => AyVariant::Ay38910,
            Self::Msx2 => AyVariant::Ym2149,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bus(model: Model) -> Bus {
        let host_time = || RtcDateTime::from_unix(1_000_000_000);
        let mut bus = Bus::new(model, Region::International, host_time);
        // Port A and C out, B in
        bus.io_write(0xAB, 0x82);
        bus
    }

    #[test]
    fn slots_select_the_pages() {
        let mut bus = bus(Model::Msx);
        assert_eq!(bus.pages(), [Device::MainRom; 4]);
        bus.io_write(0xA8, 0b11_10_01_00);
        let (first, second) = (Device::Cartridge(0), Device::Cartridge(1));
        assert_eq!(bus.pages(), [Device::MainRom, first, second, Device::Ram]);
        assert_eq!(bus.io_read(0xA8), 0b11_10_01_00);
        bus.write(0xFFFF, 0x5A);
        assert_eq!(bus.read(0xFFFF), 0x5A, "slot 3 is not expanded");
        assert_eq!(bus.read(0x4000), 0xFF);
        // DI, JP
        assert_eq!(bus.read(0x0000), 0xF3);
        bus.cartridges[1] = Some(Cartridge::new(vec![0x77; 0x4000], Mapper::Plain));
        assert_eq!(bus.read(0x8000), 0x77);
    }

    #[test]
    fn expanded_slot_and_ram_mapper() {
        let mut bus = bus(Model::Msx2);
        bus.io_write(0xA8, 0xFF);
        bus.write(0xFFFF, 0b10_10_10_00);
        assert_eq!(bus.read(0xFFFF), !0b10_10_10_00);
        assert_eq!(bus.pages()[0], Device::SubRom);
        assert_eq!(bus.read(0x0000), b'C');
        bus.io_write(0xFD, 5);
        bus.io_write(0xFE, 5);
        bus.write(0x4123, 0x5A);
        assert_eq!(bus.read(0x8123), 0x5A);
        bus.io_write(0xFE, 6);
        assert_eq!(bus.read(0x8123), 0);
        assert_eq!(bus.io_read(0xFD), 0xE5);
        // The register is hidden in another slot
        bus.io_write(0xA8, 0x3F);
        assert_eq!(bus.read(0xFFFF), 0xFF);
    }

    #[test]
    fn printer_takes_bytes() {
        let mut bus = bus(Model::Msx);
        for byte in *b"Hi\r\n" {
            assert_eq!(bus.io_read(0x90) & PRINTER_BUSY, 0);
            bus.io_write(0x91, byte);
            bus.io_write(0x90, 0);
            assert_ne!(bus.io_read(0x90) & PRINTER_BUSY, 0);
            bus.io_write(0x90, 1);
            bus.now += 100;
        }
        assert!(bus.printer.take_documents().is_empty(), "more may come");
        bus.now += 6 * CPU_HZ as u64;
        bus.run_printer();
        let documents = bus.printer.take_documents();
        assert_eq!(documents.len(), 1);
        assert_eq!(documents[0].text(), "Hi\n");
    }

    #[test]
    fn keyboard_and_joysticks() {
        let mut bus = bus(Model::Msx);
        bus.keyboard.key_event(44, true); // Space
        bus.io_write(0xAA, 0x08);
        assert_eq!(bus.io_read(0xA9), 0xFE);
        bus.io_write(0xAA, 0x07);
        assert_eq!(bus.io_read(0xA9), 0xFF);

        bus.joysticks = [buttons::LEFT | buttons::TRIGGER_A, buttons::DOWN];
        let mut read = |port_b: u8| {
            bus.io_write(0xA0, 15);
            bus.io_write(0xA1, port_b);
            bus.io_write(0xA0, 14);
            bus.io_read(0xA2) & 0x3F
        };
        assert_eq!(read(0x0F), 0x3F & !0x14);
        assert_eq!(read(0x4F), 0x3F & !0x02);
        assert_eq!(read(0x1F), 0x3F, "pin 8 is high");
        assert_eq!(read(0x0D), 0x3F & !0x34, "pin 7 is low");
    }

    #[test]
    fn tape_moves_with_the_motor() {
        let mut bus = bus(Model::Msx);
        bus.deck.insert(b"  01").unwrap();
        bus.io_write(0xA0, 14);
        let mut changes = |motor_off: u8| {
            bus.io_write(0xAA, motor_off);
            let mut last = bus.io_read(0xA2) & TAPE_IN;
            let mut count = 0;
            for _ in 0..32 {
                bus.now += CPU_HZ as u64 / 10_000;
                let level = bus.io_read(0xA2) & TAPE_IN;
                count += u32::from(level != last);
                last = level;
            }
            count
        };
        assert_eq!(changes(MOTOR_OFF), 0);
        assert_eq!(changes(0), 6);
        assert_eq!(changes(MOTOR_OFF), 0);
    }

    #[test]
    fn recording_ends_with_the_motor() {
        let mut bus = bus(Model::Msx);
        bus.deck.insert(b"").unwrap();
        for at in 0..600 {
            bus.now += 1491;
            bus.io_write(0xAA, if at % 2 == 0 { TAPE_OUT } else { 0 });
        }
        assert!(bus.deck.modified().is_none());
        bus.io_write(0xAA, MOTOR_OFF);
        assert!(bus.deck.modified().is_some());
    }

    #[test]
    fn clock_runs() {
        let mut bus = bus(Model::Msx2);
        let read = |bus: &mut Bus, register: u8| {
            bus.io_write(0xB4, register);
            bus.io_read(0xB5) & 0x0F
        };
        // 2001-09-09 01:46:40
        assert_eq!((read(&mut bus, 1), read(&mut bus, 0)), (4, 0));
        assert_eq!((read(&mut bus, 12), read(&mut bus, 11)), (2, 1));
        for _ in 0..10 {
            bus.now += CPU_HZ as u64 / 4 + 1;
            read(&mut bus, 0);
        }
        assert_eq!(read(&mut bus, 0), 2);
    }

    #[test]
    fn key_click_is_heard() {
        let mut bus = bus(Model::Msx);
        for cycle in 0..200 {
            bus.now += 1000;
            bus.io_write(0xAB, 0x0E | (cycle & 1));
        }
        let samples = bus.take_samples(2000);
        let loudest = samples.iter().map(|s| s.unsigned_abs()).max();
        assert!(loudest > Some(1000), "{loudest:?}");
    }
}

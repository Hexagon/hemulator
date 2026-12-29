//! The two processors and everything they share
//!
//! The 68000 leads: each of its accesses and pauses moves the master clock. The
//! other chips catch up when it could see or change something of theirs. The
//! chips belong to [`Hardware`], which is the memory of the Z80, because the Z80
//! reaches all of them too.

use crate::audio::Audio;
use crate::cartridge::{Cartridge, Region};
use crate::pad::Port;
use crate::vdp::{DmaSource, Vdp};
use emu_core::cpu_68000::Bus68000;
use emu_core::cpu_z80::{CpuZ80, MemoryZ80};
use serde::{Deserialize, Serialize};

/// Master clocks for a clock of each processor
pub const CPU_DIVIDER: u64 = 7;
pub const Z80_DIVIDER: u64 = 15;

/// Clocks of an access of the 68000
const ACCESS: u64 = 4 * CPU_DIVIDER;
/// The memory chips need two clocks of the 68000 for refresh now and then.
const REFRESH_PERIOD: u64 = 128 * CPU_DIVIDER;
const REFRESH: u64 = 2 * CPU_DIVIDER;
/// What it costs both processors when the Z80 uses the bus of the 68000
const Z80_BANK_WAIT: u64 = 3 * Z80_DIVIDER;
const CPU_BANK_WAIT: u64 = 8 * CPU_DIVIDER;

/// Memory that the VDP can copy from
struct MainMemory<'a> {
    cartridge: &'a Option<Cartridge>,
    ram: &'a [u8],
}

impl MainMemory<'_> {
    fn read(&self, addr: u32) -> Option<u16> {
        match addr >> 20 & 0xF {
            0x0..=0x7 => Some(
                self.cartridge
                    .as_ref()
                    .map_or(0xFFFF, |cartridge| cartridge.read_word(addr & 0x7F_FFFE)),
            ),
            0xE | 0xF => {
                let index = addr as usize & 0xFFFE;
                Some(u16::from_be_bytes([self.ram[index], self.ram[index + 1]]))
            }
            _ => None,
        }
    }
}

impl DmaSource for MainMemory<'_> {
    fn read_dma(&self, addr: u32) -> u16 {
        match (self.cartridge, addr >> 20 & 0xF) {
            (Some(cartridge), 0x0..=0x7) => cartridge.read_dma(addr),
            _ => self.read(addr).unwrap_or(0xFFFF),
        }
    }
}

/// All chips except the processors
#[derive(Serialize, Deserialize)]
pub struct Hardware {
    pub vdp: Vdp,
    pub audio: Audio,
    #[serde(skip)]
    pub cartridge: Option<Cartridge>,
    #[serde(with = "emu_core::serde_state::blob")]
    pub ram: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    pub z80_ram: Vec<u8>,
    pub ports: [Port; 3],
    pub region: Region,
    /// Upper bits of the address that the Z80 sees in its upper half
    z80_bank: u32,

    /// Time up to which the sound chips have run
    audio_clock: u64,
    /// Time of the Z80, while it runs
    z80_clock: u64,
    /// Clocks that the Z80 took from the 68000
    stolen: u64,
    /// The Z80 has used the bus of the 68000 in this instruction.
    has_used_bus: bool,
}

/// Run something of the VDP that needs the memory for DMA.
macro_rules! with_memory {
    ($hardware:expr, |$vdp:ident, $memory:ident| $body:expr) => {{
        let $memory = &MainMemory {
            cartridge: &$hardware.cartridge,
            ram: &$hardware.ram,
        };
        let $vdp = &mut $hardware.vdp;
        $body
    }};
}

impl Hardware {
    pub fn new(region: Region) -> Self {
        let master_hz = if region.is_pal() {
            53_203_424.0
        } else {
            53_693_175.0
        };
        Self {
            vdp: Vdp::new(region.is_pal()),
            audio: Audio::new(master_hz),
            cartridge: None,
            ram: vec![0; 0x1_0000],
            z80_ram: vec![0; 0x2000],
            ports: Default::default(),
            region,
            z80_bank: 0,
            audio_clock: 0,
            z80_clock: 0,
            stolen: 0,
            has_used_bus: false,
        }
    }

    pub fn run_vdp(&mut self, now: u64) {
        with_memory!(self, |vdp, memory| vdp.run_to(now, memory));
    }

    pub fn run_audio(&mut self, now: u64) {
        let clocks = now.saturating_sub(self.audio_clock);
        self.audio.run(clocks as u32);
        self.audio_clock += clocks;
    }

    // --- VDP ports ---

    fn read_vdp(&mut self, addr: u32, open: u16) -> u16 {
        match addr & 0x1C {
            0x00 => with_memory!(self, |vdp, memory| vdp.read_data(memory)),
            // The chip does not drive the upper bits.
            0x04 => self.vdp.read_control() | open & 0xFC00,
            0x08 | 0x0C => self.vdp.read_counters(),
            _ => open,
        }
    }

    fn write_vdp(&mut self, addr: u32, val: u16, now: u64) {
        match addr & 0x1C {
            0x00 => with_memory!(self, |vdp, memory| vdp.write_data(val, memory)),
            0x04 => with_memory!(self, |vdp, memory| vdp.write_control(val, memory)),
            0x10 | 0x14 => {
                self.run_audio(now);
                self.audio.write_psg(val as u8);
            }
            0x1C => self.vdp.write_test(val),
            _ => {}
        }
    }

    // --- Ports ---

    fn read_io(&self, addr: u32, now: u64) -> u8 {
        let register = addr as usize >> 1 & 15;
        match register {
            0 => {
                let region = match self.region {
                    Region::Japan => 0x00,
                    Region::Americas => 0x80,
                    Region::Europe => 0xC0,
                };
                // Nothing is connected to the expansion port.
                region | 0x20
            }
            1..=3 => self.ports[register - 1].read_data(now),
            4..=6 => self.ports[register - 4].read_control(),
            _ => self.ports[(register - 7) / 3].read_serial((register - 7) % 3),
        }
    }

    fn write_io(&mut self, addr: u32, val: u8, now: u64) {
        let register = addr as usize >> 1 & 15;
        match register {
            0 => {}
            1..=3 => self.ports[register - 1].write_data(val, now),
            4..=6 => self.ports[register - 4].write_control(val, now),
            _ => self.ports[(register - 7) / 3].write_serial((register - 7) % 3, val),
        }
    }

    // --- Main memory ---

    /// Read ROM or RAM without side effects.
    pub fn peek_word(&self, addr: u32) -> Option<u16> {
        let memory = MainMemory {
            cartridge: &self.cartridge,
            ram: &self.ram,
        };
        memory.read(addr)
    }

    /// Write a word at an even address. Some cartridges tell it from two bytes.
    fn write_memory_word(&mut self, addr: u32, val: u16) {
        if addr >> 23 != 0 {
            let [high, low] = val.to_be_bytes();
            self.write_memory(addr, high);
            self.write_memory(addr | 1, low);
        } else if let Some(cartridge) = &mut self.cartridge {
            cartridge.write_word(addr, val);
        }
    }

    fn write_memory(&mut self, addr: u32, val: u8) {
        match addr >> 20 & 0xF {
            0x0..=0x7 => {
                if let Some(cartridge) = &mut self.cartridge {
                    cartridge.write_byte(addr & 0x7F_FFFF, val);
                }
            }
            0xE | 0xF => self.ram[addr as usize & 0xFFFF] = val,
            _ => {}
        }
    }

    // --- Memory of the Z80 ---

    fn use_main_bus(&mut self) {
        self.has_used_bus = true;
        self.stolen += CPU_BANK_WAIT;
    }

    /// Read what the Z80 sees, without side effects. The chips give 0xFF.
    pub fn peek_z80(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x3FFF => self.z80_ram[addr as usize & 0x1FFF],
            0x8000.. => {
                let addr = self.z80_bank | addr as u32 & 0x7FFF;
                let word = self.peek_word(addr & !1).unwrap_or(0xFFFF);
                word.to_be_bytes()[addr as usize & 1]
            }
            _ => 0xFF,
        }
    }

    fn read_z80(&mut self, addr: u16, now: u64) -> u8 {
        match addr {
            0x4000..=0x5FFF => {
                self.run_audio(now);
                self.audio.fm_status()
            }
            0x7F00..=0x7FFF => {
                let word = self.read_vdp(addr as u32, 0xFFFF);
                word.to_be_bytes()[addr as usize & 1]
            }
            0x8000.. => {
                self.use_main_bus();
                let addr = self.z80_bank | addr as u32 & 0x7FFF;
                if addr >> 16 == 0xC0 {
                    let word = self.read_vdp(addr, 0xFFFF);
                    return word.to_be_bytes()[addr as usize & 1];
                }
                self.peek_z80(addr as u16 | 0x8000)
            }
            _ => self.peek_z80(addr),
        }
    }

    fn write_z80(&mut self, addr: u16, val: u8, now: u64) {
        match addr {
            0x0000..=0x3FFF => self.z80_ram[addr as usize & 0x1FFF] = val,
            0x4000..=0x5FFF => {
                self.run_audio(now);
                self.audio.write_fm(addr as u8 & 3, val);
            }
            0x6000..=0x60FF => {
                // The register gets its nine bits one by one.
                self.z80_bank = self.z80_bank >> 1 & 0xFF_8000 | (val as u32 & 1) << 23;
            }
            0x6100..=0x7EFF => {}
            0x7F00..=0x7FFF => self.write_vdp(addr as u32, val as u16 * 0x101, now),
            0x8000.. => {
                self.use_main_bus();
                let addr = self.z80_bank | addr as u32 & 0x7FFF;
                if addr >> 16 == 0xC0 {
                    self.write_vdp(addr, val as u16 * 0x101, now);
                } else {
                    self.write_memory(addr, val);
                }
            }
        }
    }
}

impl MemoryZ80 for Hardware {
    fn read(&mut self, addr: u16) -> u8 {
        self.read_z80(addr, self.z80_clock)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.write_z80(addr, val, self.z80_clock);
    }
}

/// State of the bus itself
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Control {
    /// Master clock
    pub clock: u64,
    next_refresh: u64,
    /// Last word on the bus. It is read again where nothing answers.
    data: u16,
    is_z80_stopped: bool,
    is_z80_reset: bool,
    /// The Z80 waits for the end of a DMA to use the bus.
    is_z80_waiting: bool,
}

pub struct MainBus {
    pub z80: CpuZ80<Hardware>,
    pub control: Control,
}

impl MainBus {
    pub fn new(region: Region) -> Self {
        Self {
            z80: CpuZ80::new(Hardware::new(region)),
            control: Control {
                clock: 0,
                next_refresh: REFRESH_PERIOD,
                data: 0,
                is_z80_stopped: false,
                is_z80_reset: true,
                is_z80_waiting: false,
            },
        }
    }

    /// What the reset button does. The rest of the console does not notice it.
    pub fn reset(&mut self) {
        self.set_z80_reset(true);
        self.control.is_z80_stopped = false;
        let hardware = self.hardware_mut();
        hardware.ports.iter_mut().for_each(Port::reset);
        if let Some(cartridge) = &mut hardware.cartridge {
            cartridge.reset();
        }
    }

    pub fn hardware(&self) -> &Hardware {
        &self.z80.memory
    }

    pub fn hardware_mut(&mut self) -> &mut Hardware {
        &mut self.z80.memory
    }

    // --- Time ---

    /// Let all chips except the sound catch up.
    pub fn sync(&mut self) {
        let now = self.control.clock;
        let hardware = self.hardware_mut();
        if let Some(cartridge) = &mut hardware.cartridge {
            cartridge.run(now);
        }
        hardware.run_vdp(now);
        self.run_z80();
        self.control.clock += std::mem::take(&mut self.hardware_mut().stolen);
    }

    fn run_z80(&mut self) {
        let now = self.control.clock;
        if self.control.is_z80_stopped || self.control.is_z80_reset {
            self.hardware_mut().z80_clock = now;
            return;
        }
        if self.control.is_z80_waiting {
            if self.hardware().vdp.holds_bus() {
                self.hardware_mut().z80_clock = now;
                return;
            }
            self.control.is_z80_waiting = false;
        }
        while self.hardware().z80_clock < now {
            let start = self.hardware().z80_clock;
            let mut cycles = 0;
            if self.hardware().vdp.z80_interrupt(start) {
                cycles = self.z80.interrupt(0xFF);
            }
            if cycles == 0 {
                cycles = self.z80.step();
            }
            let hardware = self.hardware_mut();
            hardware.z80_clock += cycles as u64 * Z80_DIVIDER;
            if std::mem::take(&mut hardware.has_used_bus) {
                hardware.z80_clock += Z80_BANK_WAIT;
                if hardware.vdp.holds_bus() {
                    self.control.is_z80_waiting = true;
                    return;
                }
            }
        }
    }

    /// Wait until the VDP has done its DMA, which keeps the 68000 off its bus.
    fn wait_for_dma(&mut self) {
        while self.hardware().vdp.holds_bus() {
            self.control.clock += 2 * CPU_DIVIDER;
            self.sync();
        }
    }

    /// Time of an access. Afterwards the other chips are where the 68000 is.
    fn begin_access(&mut self, addr: u32) {
        let control = &mut self.control;
        control.clock += ACCESS;
        let is_memory = !matches!(addr >> 20 & 0xF, 0x8..=0xD);
        if control.clock >= control.next_refresh {
            if is_memory {
                control.clock += REFRESH;
            }
            control.next_refresh = control.clock + REFRESH_PERIOD;
        }
        if !is_memory {
            self.sync();
        }
    }

    /// The VDP may have kept the bus waiting, and it may have begun a DMA.
    fn end_vdp_access(&mut self) {
        let behind = self
            .hardware()
            .vdp
            .clock()
            .saturating_sub(self.control.clock);
        self.control.clock += behind.next_multiple_of(CPU_DIVIDER);
        self.wait_for_dma();
    }

    // --- Z80 ---

    fn is_z80_bus_free(&self) -> bool {
        self.control.is_z80_stopped && !self.control.is_z80_reset
    }

    fn set_z80_reset(&mut self, is_reset: bool) {
        if is_reset && !self.control.is_z80_reset {
            let now = self.control.clock;
            let hardware = self.hardware_mut();
            hardware.run_audio(now);
            hardware.audio.reset_fm();
            self.z80.reset();
            self.control.is_z80_waiting = false;
        }
        self.control.is_z80_reset = is_reset;
    }

    // --- Addresses outside of the memory ---

    /// Read a register. Those with 8 bits show them in both halves, and the Z80
    /// side has a byte for each address.
    fn read_device(&mut self, addr: u32) -> u16 {
        let now = self.control.clock;
        let open = self.control.data;
        match addr >> 16 & 0xFF {
            0xA0 => {
                if !self.is_z80_bus_free() {
                    return open;
                }
                self.control.clock += CPU_DIVIDER;
                let addr = addr as u16 & 0x7FFF;
                self.hardware_mut().read_z80(addr, now) as u16 * 0x101
            }
            0xA1 => match addr & 0xFF00 {
                0x0000 if addr & 0xE0 == 0 => self.hardware().read_io(addr, now) as u16 * 0x101,
                // Bit 0 of the upper byte is 0 when the Z80 has let go of its bus.
                0x1100 => open & !0x0100 | (!self.is_z80_bus_free() as u16) << 8,
                0x5000 => {
                    let cartridge = self.hardware_mut().cartridge.as_mut();
                    let svp = cartridge.and_then(Cartridge::svp_mut);
                    svp.map_or(open, |svp| svp.read_register(addr))
                }
                _ => open,
            },
            0xC0..=0xDF if addr & 0x07_00E0 == 0 => {
                let val = self.hardware_mut().read_vdp(addr, open);
                self.end_vdp_access();
                val
            }
            _ => open,
        }
    }

    /// Write to a register. `val` has a byte in both halves.
    fn write_device(&mut self, addr: u32, val: u16, is_byte: bool) {
        let now = self.control.clock;
        let is_upper = !is_byte || addr & 1 == 0;
        match addr >> 16 & 0xFF {
            0xA0 => {
                if self.is_z80_bus_free() {
                    self.control.clock += CPU_DIVIDER;
                    let addr = addr as u16 & 0x7FFF;
                    // A word only gets there with its upper byte.
                    self.hardware_mut().write_z80(addr, (val >> 8) as u8, now);
                }
            }
            0xA1 => match addr & 0xFF00 {
                0x0000 if addr & 0xE0 == 0 => self.hardware_mut().write_io(addr, val as u8, now),
                0x1100 if is_upper => self.control.is_z80_stopped = val & 0x100 != 0,
                0x1200 if is_upper => self.set_z80_reset(val & 0x100 == 0),
                0x3000 => {
                    if let Some(cartridge) = &mut self.hardware_mut().cartridge {
                        cartridge.write_register(addr | 1, val as u8);
                    }
                }
                0x5000 => {
                    let cartridge = self.hardware_mut().cartridge.as_mut();
                    if let Some(svp) = cartridge.and_then(Cartridge::svp_mut) {
                        svp.write_register(addr, val);
                    }
                }
                _ => {}
            },
            0xC0..=0xDF if addr & 0x07_00E0 == 0 => {
                self.hardware_mut().write_vdp(addr, val, now);
                self.end_vdp_access();
            }
            _ => {}
        }
    }

    /// Read a word, or the word around a byte.
    fn read(&mut self, addr: u32) -> u16 {
        let addr = addr & 0xFF_FFFF;
        self.begin_access(addr);
        let val = match self.hardware().peek_word(addr & !1) {
            Some(val) => val,
            None => self.read_device(addr),
        };
        self.control.data = val;
        val
    }
}

impl Bus68000 for MainBus {
    fn read_word(&mut self, addr: u32, _function: u8) -> u16 {
        self.read(addr)
    }

    fn read_byte(&mut self, addr: u32, _function: u8) -> u8 {
        self.read(addr).to_be_bytes()[addr as usize & 1]
    }

    fn write_word(&mut self, addr: u32, val: u16, _function: u8) {
        let addr = addr & 0xFF_FFFE;
        self.begin_access(addr);
        if self.hardware().peek_word(addr).is_some() {
            self.hardware_mut().write_memory_word(addr, val);
        } else {
            self.write_device(addr, val, false);
        }
    }

    fn write_byte(&mut self, addr: u32, val: u8, _function: u8) {
        let addr = addr & 0xFF_FFFF;
        self.begin_access(addr);
        if self.hardware().peek_word(addr).is_some() {
            self.hardware_mut().write_memory(addr, val);
        } else {
            self.write_device(addr, val as u16 * 0x101, true);
        }
    }

    fn idle(&mut self, clocks: u32) {
        self.control.clock += clocks as u64 * CPU_DIVIDER;
    }

    /// The console does not support the cycle: what TAS writes gets lost.
    fn test_and_set(&mut self, addr: u32, function: u8) -> u8 {
        let val = self.read_byte(addr, function);
        self.idle(6);
        val
    }

    fn interrupt_level(&mut self) -> u8 {
        self.sync();
        let now = self.control.clock;
        self.hardware().vdp.interrupt_level(now)
    }

    fn acknowledge_interrupt(&mut self, level: u8) -> u8 {
        self.idle(4);
        self.sync();
        self.hardware_mut().vdp.acknowledge_interrupt();
        24 + level
    }
}

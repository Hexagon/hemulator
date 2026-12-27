//! Sega Master System memory bus implementation
//!
//! Supports 9 mapper types:
//! 1. **None** – No banking, ROM ≤ 48 KB, direct mapping
//! 2. **Sega** – Standard SMS mapper ($FFFD/$FFFE/$FFFF)
//! 3. **Codemasters** – ROM-area writes at $0000/$4000/$8000
//! 4. **Korean** – Single register at $A000 (banks slot 2)
//! 5. **Korean8k** – Four 8 KB banks via $4000/$6000/$8000/$A000
//! 6. **MSX** – Registers at $0000/$0001/$0002/$0003
//! 7. **Nemesis** – Starts with last ROM bank in slot 0
//! 8. **FourPak** – 4PAK All Action multicart ($3FFE/$7FFE/$BFFE)
//! 9. **Janggun** – Janggun-ui Adeul extended Korean mapper

use crate::light_phaser::LightPhaser;
use crate::paddle::Paddle;
use crate::psg::SmsPsg;
use crate::vdp::Vdp;
use emu_core::cpu_z80::MemoryZ80;
use emu_core::logging::{log, LogCategory, LogLevel};

// ---------------------------------------------------------------------------
// Mapper type enum
// ---------------------------------------------------------------------------

/// All recognised SMS/GG mapper types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MapperType {
    /// No banking – ROM ≤ 48 KB.
    None,
    /// Standard Sega mapper ($FFFD / $FFFE / $FFFF in RAM).
    Sega,
    /// Codemasters mapper (writes to $0000 / $4000 / $8000 in ROM area).
    Codemasters,
    /// Korean mapper – single $A000 register banks slot 2.
    Korean,
    /// Korean 8 K mapper – four 8 KB registers at $4000 / $6000 / $8000 / $A000.
    Korean8k,
    /// MSX-style mapper – registers at $0000–$0003.
    Msx,
    /// Nemesis / "The Castle" – slot 0 starts at last bank.
    Nemesis,
    /// 4PAK All Action multicart ($3FFE / $7FFE / $BFFE).
    FourPak,
    /// Janggun-ui Adeul (Korean extended mapper with 8 KB pages + XOR).
    Janggun,
}

impl MapperType {
    /// Human-readable name used for logging and debug UI.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Sega => "Sega",
            Self::Codemasters => "Codemasters",
            Self::Korean => "Korean",
            Self::Korean8k => "Korean 8K",
            Self::Msx => "MSX",
            Self::Nemesis => "Nemesis",
            Self::FourPak => "4PAK All Action",
            Self::Janggun => "Janggun",
        }
    }
}

// ---------------------------------------------------------------------------
// Mapper auto-detection
// ---------------------------------------------------------------------------

/// Detect the mapper type from a ROM image.
///
/// Detection order:
/// 1. CRC32 database for known special-mapper games
/// 2. Codemasters checksum heuristic
/// 3. Size-based: ≤ 48 KB → None, > 48 KB → Sega
fn detect_mapper(rom: &[u8]) -> MapperType {
    // --- CRC32 database for uncommon mappers ----------------------------------
    let crc = crc32(rom);

    if let Some(mt) = crc_lookup(crc) {
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("SMS mapper: detected {} via CRC32 {:08X}", mt.name(), crc)
        });
        return mt;
    }

    // --- Codemasters checksum heuristic --------------------------------------
    if is_codemasters(rom) {
        log(LogCategory::Bus, LogLevel::Info, || {
            "SMS mapper: detected Codemasters via checksum".to_string()
        });
        return MapperType::Codemasters;
    }

    // --- Fallback by size ----------------------------------------------------
    if rom.len() <= 0xC000 {
        MapperType::None
    } else {
        MapperType::Sega
    }
}

/// Simple CRC32 (used only for mapper detection, no crypto needed).
fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Lookup a CRC32 in the built-in database of known special-mapper games.
fn crc_lookup(crc: u32) -> Option<MapperType> {
    // Korean mapper ($A000 register)
    const KOREAN: &[u32] = &[
        0x17AB6883, // Sangokushi 3 (KR)
        0x77EFE84A, // Dodgeball King (KR)
        0xA05258F5, // Jang Pung II (KR)
        0x929222C4, // Jang Pung 3 (KR)
    ];

    // Korean 8K mapper ($4000/$6000/$8000/$A000)
    const KOREAN_8K: &[u32] = &[
        0x89B79E77, // Zemina - Wonsiin (KR)
        0x18FB98A3, // Zemina - Street Master (KR)
        0x97D03541, // Zemina - Cyborg Z (KR)
        0xA67F2A5C, // Zemina - F-1 Spirit (KR)
        0x0A77FA5E, // Zemina - Knightmare (KR)
        0xDAB66797, // Zemina - Nemesis (KR)
        0x83F0EEDE, // Zemina - Nemesis 2 (KR)
        0xF89AF3CC, // Zemina - Super Boy II (KR)
    ];

    // MSX mapper ($0000-$0003)
    const MSX: &[u32] = &[
        0x0A440F96, // Zemina - MSX adapter games
        0x2BCDB8FA, // Zemina - Wonsiin II (KR)
    ];

    // Nemesis / The Castle
    const NEMESIS: &[u32] = &[
        0x2E366CCF, // The Castle (KR)
    ];

    // 4PAK All Action
    const FOURPAK: &[u32] = &[
        0xD8084A30, // 4 PAK All Action (AU)
    ];

    // Janggun-ui Adeul
    const JANGGUN: &[u32] = &[
        0x192949D5, // Janggun-ui Adeul (KR)
    ];

    if KOREAN.contains(&crc) {
        return Some(MapperType::Korean);
    }
    if KOREAN_8K.contains(&crc) {
        return Some(MapperType::Korean8k);
    }
    if MSX.contains(&crc) {
        return Some(MapperType::Msx);
    }
    if NEMESIS.contains(&crc) {
        return Some(MapperType::Nemesis);
    }
    if FOURPAK.contains(&crc) {
        return Some(MapperType::FourPak);
    }
    if JANGGUN.contains(&crc) {
        return Some(MapperType::Janggun);
    }
    None
}

/// Whether a ROM has the header of Codemasters. It holds a checksum at $7FE6 and
/// the same number negated at $7FE8. These cartridges can have the header of Sega
/// too, since the BIOS of export consoles asks for it.
fn is_codemasters(rom: &[u8]) -> bool {
    let Some(&[a, b, c, d]) = rom.get(0x7FE6..0x7FEA) else {
        return false;
    };
    let checksum = u16::from_le_bytes([a, b]);
    checksum != 0 && checksum.wrapping_neg() == u16::from_le_bytes([c, d])
}

/// The ROM without the 512 bytes that some copiers put in front of it
fn without_copier_header(mut rom: Vec<u8>) -> Vec<u8> {
    if rom.len() % 0x4000 == 512 {
        rom.drain(..512);
    }
    rom
}

// ---------------------------------------------------------------------------
// SMS Memory bus
// ---------------------------------------------------------------------------

/// What the BIOS leaves in port $3E when it starts a cartridge
const MEMORY_CONTROL_AFTER_BIOS: u8 = 0xAB;

/// RAM on a cartridge with the Sega mapper
const CART_RAM_SIZE: usize = 0x8000;

/// Registers of the connector of the Game Gear for a cable to another one
/// (ports $01-$05). Nothing is connected.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct LinkPort {
    /// Levels of the seven pins that are outputs
    data: u8,
    /// Bits 0-6: pins that are inputs. Bit 7 set: pin 6 causes no NMI.
    direction: u8,
    /// Last byte sent over the serial line
    sent: u8,
    /// Speed (bits 6-7), and whether receiving (5), sending (4) and the interrupt
    /// for received bytes (3) are on
    serial_mode: u8,
}

impl Default for LinkPort {
    fn default() -> Self {
        Self {
            data: 0x7F,
            direction: 0xFF,
            sent: 0,
            serial_mode: 0,
        }
    }
}

impl LinkPort {
    fn read(&self, port: u8) -> u8 {
        match port {
            // Inputs are pulled up
            1 => self.data & (0x80 | !self.direction) | self.direction & 0x7F,
            2 => self.direction,
            3 => self.sent,
            4 => 0xFF,
            // Bits 0-2, about bytes on their way, are clear: what is sent goes
            // nowhere, and nothing comes
            _ => self.serial_mode,
        }
    }

    fn write(&mut self, port: u8, value: u8) {
        match port {
            1 => self.data = value,
            2 => self.direction = value,
            3 => self.sent = value,
            5 => self.serial_mode = value & 0xF8,
            _ => {}
        }
    }
}

/// SMS Memory bus
///
/// Memory Map:
/// - 0x0000-0xBFFF: ROM (up to 48KB direct mapped, or banked)
/// - 0xC000-0xDFFF: RAM (8KB)
/// - 0xE000-0xFFFF: RAM mirror
///
/// BIOS Support:
/// - When bit 3 of memory control (port 0x3E) is 0, BIOS is mapped at 0x0000-0x03FF (1KB)
/// - When bit 3 is set, cartridge ROM is mapped starting at 0x0000
///
/// I/O Ports:
/// - 0x7E/0x7F: PSG
/// - 0xBE: VDP data port
/// - 0xBF: VDP control/status port
/// - 0xDC/0xDD: Controller ports
/// - 0x3E: Memory control (banking, BIOS enable)
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SmsMemory {
    // ROM data
    #[serde(skip)]
    rom: Vec<u8>,

    // BIOS ROM (1KB or 8KB, optional)
    #[serde(skip)]
    bios: Vec<u8>,

    // RAM (8KB)
    #[serde(with = "emu_core::serde_state::blob_inline")]
    ram: [u8; 0x2000],

    // VDP, which has a state of its own
    #[serde(skip)]
    pub(crate) vdp: Vdp,

    // PSG, which has a state of its own
    #[serde(skip)]
    pub(crate) psg: SmsPsg,

    // --------------- Mapper --------------------------------------------------
    /// Active mapper type.
    mapper_type: MapperType,

    /// Number of 16 KB ROM banks.
    num_banks: usize,

    /// Number of 8 KB ROM banks (used by Korean8k / MSX / Janggun).
    num_8k_banks: usize,

    // -- Sega mapper state --
    /// Sega-style 16 KB bank registers: [slot0, slot1, slot2].
    /// Also used by Korean, Nemesis, FourPak as their base registers.
    sega_banks: [usize; 3],

    /// Sega mapper: cartridge RAM (up to 32 KB, battery-backed).
    #[serde(with = "emu_core::serde_state::blob")]
    cart_ram: Vec<u8>,

    /// Sega mapper: cartridge RAM enabled (bit 3 of $FFFC).
    cart_ram_enabled: bool,

    /// Sega mapper: cart RAM bank select (bit 2 of $FFFC → 0 or 1).
    cart_ram_bank: usize,

    // -- Codemasters mapper state --
    codemasters_banks: [usize; 3],

    // -- Korean 8K mapper state --
    /// Four 8 KB bank indices for slots at $4000-$5FFF … $A000-$BFFF.
    korean_8k_banks: [usize; 4],

    // -- MSX mapper state --
    /// Four 8 KB bank indices mapped via $0000-$0003.
    msx_banks: [usize; 4],

    // -- Nemesis mapper state --
    /// Once the first write to $0000 occurs, switch from start-up mode.
    nemesis_activated: bool,

    // -- Janggun mapper state --
    /// Six 8 KB sub-bank indices (slots 0,1,2 each have two 8 KB halves).
    janggun_banks: [usize; 6],

    /// Janggun control byte (bit 6 = enable XOR for slot 2 low, bit 7 = slot 2 high).
    janggun_control: u8,

    // --------------- Controller / memory control ----------------------------
    /// Buttons of each controller, 0 = pressed: up, down, left, right, 1, 2
    controller_1: u8,
    controller_2: u8,

    /// Memory control register (port $3E). A set bit turns off: 2 = the
    /// controller ports, 3 = BIOS, 4 = RAM, 5 = card, 6 = cartridge, 7 = expansion
    memory_control: u8,

    /// I/O port control register (port $3F): direction and level of the TR and TH
    /// pins of the controller ports. Bits 0-3 are the directions of A TR, A TH,
    /// B TR and B TH (1 = input), bits 4-7 the levels of those that are outputs.
    io_control: u8,

    /// True if this bus is for a Game Gear system
    is_game_gear: bool,

    /// Game Gear Start button state (active low: bit 7 = 0 when pressed)
    gg_start_button: u8,

    /// The light gun in the first port, in place of the control pad
    #[serde(skip)]
    pub light_phaser: Option<LightPhaser>,
    /// In the first port
    #[serde(skip)]
    pub paddle: Option<Paddle>,

    #[serde(default)]
    link_port: LinkPort,

    /// Current cycle position within the scanline (set by system, used for H-counter latching)
    cycle_in_scanline: u32,
}

impl SmsMemory {
    /// Create a new SMS memory bus.
    pub fn new(rom: Vec<u8>, vdp: Vdp, psg: SmsPsg) -> Self {
        let mapper_type = detect_mapper(&rom);
        let num_banks = rom.len().div_ceil(0x4000).max(1);
        let num_8k_banks = rom.len().div_ceil(0x2000).max(1);

        log(LogCategory::Bus, LogLevel::Info, || {
            format!(
                "SMS: ROM size={} KB, mapper={}, 16K banks={}, 8K banks={}",
                rom.len() / 1024,
                mapper_type.name(),
                num_banks,
                num_8k_banks
            )
        });

        let (sega_banks, codemasters_banks) = match mapper_type {
            MapperType::Codemasters => ([0, 1, 2], [0, 1, 0]),
            MapperType::Nemesis => {
                let last = num_banks.saturating_sub(1);
                ([last, 1, 2], [0, 1, 0])
            }
            _ => ([0, 1, 2], [0, 1, 0]),
        };

        Self {
            rom,
            bios: Vec::new(),
            ram: [0; 0x2000],
            vdp,
            psg,
            mapper_type,
            num_banks,
            num_8k_banks,
            sega_banks,
            cart_ram: Vec::new(),
            cart_ram_enabled: false,
            cart_ram_bank: 0,
            codemasters_banks,
            korean_8k_banks: [0, 1, 2, 3],
            msx_banks: [0, 1, 2, 3],
            nemesis_activated: false,
            janggun_banks: [0, 1, 2, 3, 4, 5],
            janggun_control: 0,
            controller_1: 0xFF,
            controller_2: 0xFF,
            memory_control: MEMORY_CONTROL_AFTER_BIOS,
            io_control: 0xFF, // All pins input, all outputs high
            is_game_gear: false,
            link_port: LinkPort::default(),
            gg_start_button: 0x80, // Not pressed (active low)
            light_phaser: None,
            paddle: None,
            cycle_in_scanline: 0,
        }
    }

    /// Create a new Game Gear memory bus.
    pub fn new_game_gear(rom: Vec<u8>, vdp: Vdp, psg: SmsPsg) -> Self {
        let mut bus = Self::new(rom, vdp, psg);
        bus.is_game_gear = true;
        bus
    }

    // -----------------------------------------------------------------------
    // Public helpers
    // -----------------------------------------------------------------------

    /// Get the active mapper type.
    pub fn mapper_type(&self) -> MapperType {
        self.mapper_type
    }

    /// Force a specific mapper type (for manual override / debugging).
    #[allow(dead_code)]
    pub fn set_mapper_type(&mut self, mt: MapperType) {
        self.mapper_type = mt;
        // Re-initialise mapper-specific state
        match mt {
            MapperType::Codemasters => {
                self.codemasters_banks = [0, 1, 0];
            }
            MapperType::Nemesis => {
                let last = self.num_banks.saturating_sub(1);
                self.sega_banks = [last, 1, 2];
                self.nemesis_activated = false;
            }
            MapperType::Korean8k => {
                self.korean_8k_banks = [0, 1, 2, 3];
            }
            MapperType::Msx => {
                self.msx_banks = [0, 1, 2, 3];
            }
            MapperType::Janggun => {
                self.janggun_banks = [0, 1, 2, 3, 4, 5];
                self.janggun_control = 0;
            }
            _ => {}
        }
    }

    /// Load BIOS ROM.
    pub fn load_bios(&mut self, bios: Vec<u8>) {
        self.bios = bios;
        if !self.bios.is_empty() {
            self.memory_control &= !0x08; // Enable BIOS
        } else {
            self.memory_control = MEMORY_CONTROL_AFTER_BIOS;
        }
    }

    /// Load cartridge ROM (preserves BIOS).
    pub fn load_rom(&mut self, rom: Vec<u8>) {
        let rom = without_copier_header(rom);
        let mt = detect_mapper(&rom);
        self.num_banks = rom.len().div_ceil(0x4000).max(1);
        self.num_8k_banks = rom.len().div_ceil(0x2000).max(1);
        self.rom = rom;
        self.mapper_type = mt;

        self.cart_ram.clear();
        self.power_on();

        log(LogCategory::Bus, LogLevel::Info, || {
            format!(
                "SMS: Loaded ROM {} KB, mapper={}",
                self.rom.len() / 1024,
                mt.name()
            )
        });
    }

    /// The state after the power is switched on. The RAM of the cartridge keeps its
    /// contents, since there may be a battery.
    pub fn power_on(&mut self) {
        let first_bank = match self.mapper_type {
            MapperType::Nemesis => self.num_banks - 1,
            _ => 0,
        };
        self.sega_banks = [first_bank, 1, 2];
        self.nemesis_activated = false;
        self.codemasters_banks = [0, 1, 0];
        self.korean_8k_banks = [0, 1, 2, 3];
        self.msx_banks = [0, 1, 2, 3];
        self.janggun_banks = [0, 1, 2, 3, 4, 5];
        self.janggun_control = 0;
        self.cart_ram_enabled = false;
        self.cart_ram_bank = 0;
        self.ram.fill(0);
        self.io_control = 0xFF;
        self.link_port = LinkPort::default();
        self.cycle_in_scanline = 0;
        self.memory_control = MEMORY_CONTROL_AFTER_BIOS;
        if !self.bios.is_empty() {
            self.memory_control &= !0x08; // The BIOS runs first
        } else if !self.is_game_gear {
            // Programs that write to port $3E take the value from here
            self.ram[0] = MEMORY_CONTROL_AFTER_BIOS;
        }
    }

    /// Check if BIOS is currently enabled.
    pub fn is_bios_enabled(&self) -> bool {
        (self.memory_control & 0x08) == 0 && !self.bios.is_empty()
    }

    // -----------------------------------------------------------------------
    // Controller helpers
    // -----------------------------------------------------------------------

    pub fn set_controller_1(&mut self, state: u8) {
        self.controller_1 = state;
    }

    /// Buttons of what is in the first port
    fn port_1(&self) -> u8 {
        if let Some(paddle) = &self.paddle {
            return paddle.lines(Self::driven_level(self.io_control, 1));
        }
        match self.light_phaser {
            Some(phaser) if phaser.trigger => !0x10,
            Some(_) => 0xFF,
            None => self.controller_1,
        }
    }

    /// Tell the paddle the time, and show the beam to the Light Phaser.
    pub fn run_controllers(&mut self, line: i32) {
        if let Some(paddle) = &mut self.paddle {
            paddle.run_to(
                line as u32 * crate::system::CYCLES_PER_LINE as u32 + self.cycle_in_scanline,
            );
        }
        let Some(phaser) = &mut self.light_phaser else {
            return;
        };
        let dot = self.cycle_in_scanline * 3 / 2;
        if let Some(column) = phaser.look(line, dot as i32) {
            let cycle = column as u32 * 2 / 3;
            self.vdp.latch_h_counter(cycle);
        }
    }

    pub fn set_controller_2(&mut self, state: u8) {
        self.controller_2 = state;
    }
    /// Update the current cycle position within the scanline (called by system each step).
    pub fn set_cycle_in_scanline(&mut self, cycle: u32) {
        self.cycle_in_scanline = cycle;
    }

    /// Level that port $3F puts on a pin, or `None` if the pin is an input.
    /// Pins: 0 = A TR, 1 = A TH, 2 = B TR, 3 = B TH.
    fn driven_level(io_control: u8, pin: u8) -> Option<bool> {
        (io_control & (1 << pin) == 0).then_some(io_control & (0x10 << pin) != 0)
    }

    /// `value` with a bit replaced by the level of a pin that is an output.
    ///
    /// Consoles sold outside of Japan let the CPU read these levels back, which
    /// is how games find out where they run.
    fn with_pin(&self, value: u8, bit: u8, pin: u8) -> u8 {
        match Self::driven_level(self.io_control, pin) {
            Some(high) => value & !(1 << bit) | (high as u8) << bit,
            None => value,
        }
    }

    /// Compute effective TH pin levels from an io_control value.
    /// Returns (th_a_high, th_b_high).
    fn th_levels(io_control: u8) -> (bool, bool) {
        (
            Self::driven_level(io_control, 1).unwrap_or(true),
            Self::driven_level(io_control, 3).unwrap_or(true),
        )
    }

    /// Set the Game Gear Start button state (bit 7: 0 = pressed, 0x80 = not pressed).
    pub fn set_gg_start_button(&mut self, pressed: bool) {
        self.gg_start_button = if pressed { 0x00 } else { 0x80 };
    }

    /// Returns true if this is a Game Gear bus.
    #[allow(dead_code)]
    pub fn is_game_gear(&self) -> bool {
        self.is_game_gear
    }

    // -----------------------------------------------------------------------
    // Save states
    // -----------------------------------------------------------------------

    /// Whether this memory, read from a save state, fits the cartridge in
    /// `current`.
    pub fn fits(&self, current: &SmsMemory) -> bool {
        self.mapper_type == current.mapper_type
            && self.num_banks == current.num_banks
            && self.num_8k_banks == current.num_8k_banks
            && matches!(self.cart_ram.len(), 0 | CART_RAM_SIZE)
            && self.is_game_gear == current.is_game_gear
    }

    /// RAM of the cartridge. Empty until the game has used it.
    pub fn cart_ram(&self) -> &[u8] {
        &self.cart_ram
    }

    /// RAM of the cartridge, even if the game has not used it yet
    pub fn cart_ram_mut(&mut self) -> &mut [u8] {
        self.cart_ram.resize(CART_RAM_SIZE, 0);
        &mut self.cart_ram
    }

    /// Continue from `state`, which [`Self::fits`], with the ROMs and chips
    /// that are in this memory.
    pub fn restore(&mut self, mut state: SmsMemory) {
        state.rom = std::mem::take(&mut self.rom);
        state.bios = std::mem::take(&mut self.bios);
        state.vdp = std::mem::take(&mut self.vdp);
        state.psg = std::mem::take(&mut self.psg);
        state.light_phaser = self.light_phaser;
        state.paddle = self.paddle;
        *self = state;
    }

    // -----------------------------------------------------------------------
    // -----------------------------------------------------------------------
    // ROM read helper (with bounds check)
    // -----------------------------------------------------------------------

    #[inline(always)]
    fn rom_byte(&self, offset: usize) -> u8 {
        self.rom.get(offset).copied().unwrap_or(0xFF)
    }

    // -----------------------------------------------------------------------
    // Per-mapper READ helpers
    // -----------------------------------------------------------------------

    /// Read for **None** mapper (no banking).
    fn read_none(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0xBFFF => self.rom_byte(addr as usize),
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **Sega** mapper.
    fn read_sega(&self, addr: u16) -> u8 {
        match addr {
            // First 1 KB is ALWAYS pinned to the start of ROM (never remapped).
            0x0000..=0x03FF => self.rom_byte(addr as usize),
            // Rest of slot 0 respects $FFFD bank register.
            0x0400..=0x3FFF => self.rom_byte(self.sega_banks[0] * 0x4000 + addr as usize),
            0x4000..=0x7FFF => {
                self.rom_byte(self.sega_banks[1] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0x8000..=0xBFFF => {
                if self.cart_ram_enabled && !self.cart_ram.is_empty() {
                    let offset = self.cart_ram_bank * 0x4000 + (addr & 0x3FFF) as usize;
                    self.cart_ram.get(offset).copied().unwrap_or(0xFF)
                } else {
                    self.rom_byte(self.sega_banks[2] * 0x4000 + (addr & 0x3FFF) as usize)
                }
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **Codemasters** mapper.
    fn read_codemasters(&self, addr: u16) -> u8 {
        match addr {
            // No first-1KB pinning – entire slot 0 is remappable.
            0x0000..=0x3FFF => self.rom_byte(self.codemasters_banks[0] * 0x4000 + addr as usize),
            0x4000..=0x7FFF => {
                self.rom_byte(self.codemasters_banks[1] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0x8000..=0xBFFF => {
                self.rom_byte(self.codemasters_banks[2] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **Korean** mapper (single $A000 register, banks slot 2).
    fn read_korean(&self, addr: u16) -> u8 {
        match addr {
            // Slots 0 & 1 fixed.
            0x0000..=0x3FFF => self.rom_byte(addr as usize), // always bank 0
            0x4000..=0x7FFF => self.rom_byte(0x4000 + (addr & 0x3FFF) as usize), // always bank 1
            0x8000..=0xBFFF => {
                self.rom_byte(self.sega_banks[2] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **Korean 8K** mapper.
    fn read_korean_8k(&self, addr: u16) -> u8 {
        match addr {
            // $0000-$3FFF: fixed to first 16 KB of ROM.
            0x0000..=0x3FFF => self.rom_byte(addr as usize),
            // $4000-$5FFF: bank[0]
            0x4000..=0x5FFF => {
                self.rom_byte(self.korean_8k_banks[0] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            // $6000-$7FFF: bank[1]
            0x6000..=0x7FFF => {
                self.rom_byte(self.korean_8k_banks[1] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            // $8000-$9FFF: bank[2]
            0x8000..=0x9FFF => {
                self.rom_byte(self.korean_8k_banks[2] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            // $A000-$BFFF: bank[3]
            0xA000..=0xBFFF => {
                self.rom_byte(self.korean_8k_banks[3] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **MSX** mapper (registers at $0000-$0003).
    fn read_msx(&self, addr: u16) -> u8 {
        match addr {
            // $0000-$1FFF: msx_banks[0]
            0x0000..=0x1FFF => self.rom_byte(self.msx_banks[0] * 0x2000 + (addr & 0x1FFF) as usize),
            // $2000-$3FFF: msx_banks[1]
            0x2000..=0x3FFF => self.rom_byte(self.msx_banks[1] * 0x2000 + (addr & 0x1FFF) as usize),
            // $4000-$5FFF: msx_banks[2]
            0x4000..=0x5FFF => self.rom_byte(self.msx_banks[2] * 0x2000 + (addr & 0x1FFF) as usize),
            // $6000-$7FFF: msx_banks[3]
            0x6000..=0x7FFF => self.rom_byte(self.msx_banks[3] * 0x2000 + (addr & 0x1FFF) as usize),
            // $8000-$BFFF: fixed to last 16 KB of ROM
            0x8000..=0xBFFF => {
                let last_16k_start = self.rom.len().saturating_sub(0x4000);
                self.rom_byte(last_16k_start + (addr & 0x3FFF) as usize)
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **Nemesis** mapper.
    fn read_nemesis(&self, addr: u16) -> u8 {
        match addr {
            // First 1 KB always pinned.
            0x0000..=0x03FF => self.rom_byte(addr as usize),
            0x0400..=0x3FFF => self.rom_byte(self.sega_banks[0] * 0x4000 + addr as usize),
            0x4000..=0x7FFF => {
                self.rom_byte(self.sega_banks[1] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0x8000..=0xBFFF => {
                self.rom_byte(self.sega_banks[2] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **4PAK All Action** mapper.
    fn read_fourpak(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x3FFF => self.rom_byte(self.sega_banks[0] * 0x4000 + addr as usize),
            0x4000..=0x7FFF => {
                self.rom_byte(self.sega_banks[1] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0x8000..=0xBFFF => {
                self.rom_byte(self.sega_banks[2] * 0x4000 + (addr & 0x3FFF) as usize)
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    /// Read for **Janggun** mapper (8 KB sub-banks with optional XOR).
    fn read_janggun(&self, addr: u16) -> u8 {
        match addr {
            // Slot 0 low / high
            0x0000..=0x1FFF => {
                self.rom_byte(self.janggun_banks[0] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            0x2000..=0x3FFF => {
                self.rom_byte(self.janggun_banks[1] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            // Slot 1 low / high
            0x4000..=0x5FFF => {
                self.rom_byte(self.janggun_banks[2] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            0x6000..=0x7FFF => {
                self.rom_byte(self.janggun_banks[3] * 0x2000 + (addr & 0x1FFF) as usize)
            }
            // Slot 2 low / high (may XOR data bytes)
            0x8000..=0x9FFF => {
                let b = self.rom_byte(self.janggun_banks[4] * 0x2000 + (addr & 0x1FFF) as usize);
                if (self.janggun_control & 0x40) != 0 {
                    b ^ 0xFF
                } else {
                    b
                }
            }
            0xA000..=0xBFFF => {
                let b = self.rom_byte(self.janggun_banks[5] * 0x2000 + (addr & 0x1FFF) as usize);
                if (self.janggun_control & 0x80) != 0 {
                    b ^ 0xFF
                } else {
                    b
                }
            }
            0xC000..=0xFFFF => self.ram[(addr & 0x1FFF) as usize],
        }
    }

    // -----------------------------------------------------------------------
    // Per-mapper WRITE helpers
    // -----------------------------------------------------------------------

    /// Write for the **Sega** mapper.
    fn write_sega(&mut self, addr: u16, val: u8) {
        match addr {
            0x8000..=0xBFFF if self.cart_ram_enabled && !self.cart_ram.is_empty() => {
                let offset = self.cart_ram_bank * 0x4000 + (addr & 0x3FFF) as usize;
                if offset < self.cart_ram.len() {
                    self.cart_ram[offset] = val;
                }
            }
            0xC000..=0xFFFF => {
                let ram_addr = (addr & 0x1FFF) as usize;
                self.ram[ram_addr] = val;
                // Only the dedicated mapper-register addresses $FFFC-$FFFF trigger
                // bank updates.  Their RAM mirror at $DFFC-$DFFF shares the same
                // physical bytes but must NOT update the mapper – the real SMS
                // hardware mapper decoder only fires on the $FFFC-$FFFF range.
                //
                // Each register is updated independently — writing $FFFC must NOT
                // re-read $FFFD/$FFFE/$FFFF from RAM, because the RAM mirror copies
                // may have been zeroed by LDIR ($C000-$DFFF clear) without triggering
                // a mapper update.  Re-reading all banks would reset them to zero.
                // (Phantasy Star writes $FFFC=$80 after boot RAM clear, which was
                // resetting slot 1/2 banks to 0 and causing a crash.)
                let nb = self.num_banks.max(1);
                match addr {
                    0xFFFC => {
                        self.cart_ram_enabled = (val & 0x08) != 0;
                        self.cart_ram_bank = ((val >> 2) & 1) as usize;
                        if self.cart_ram_enabled && self.cart_ram.is_empty() {
                            self.cart_ram.resize(CART_RAM_SIZE, 0);
                        }
                    }
                    0xFFFD => {
                        self.sega_banks[0] = (val as usize) % nb;
                    }
                    0xFFFE => {
                        self.sega_banks[1] = (val as usize) % nb;
                    }
                    0xFFFF => {
                        self.sega_banks[2] = (val as usize) % nb;
                    }
                    _ => {}
                }
            }
            _ => {} // writes to ROM area ignored
        }
    }

    /// Write for the **Codemasters** mapper.
    fn write_codemasters(&mut self, addr: u16, val: u8) {
        let nb = self.num_banks.max(1);
        match addr {
            0x0000..=0x3FFF => {
                self.codemasters_banks[0] = (val as usize) % nb;
            }
            0x4000..=0x7FFF => {
                self.codemasters_banks[1] = (val as usize) % nb;
            }
            0x8000..=0xBFFF => {
                self.codemasters_banks[2] = (val as usize) % nb;
            }
            0xC000..=0xFFFF => {
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
        }
    }

    /// Write for the **Korean** mapper.
    fn write_korean(&mut self, addr: u16, val: u8) {
        match addr {
            0xA000 => {
                self.sega_banks[2] = (val as usize) % self.num_banks.max(1);
            }
            0xC000..=0xFFFF => {
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
            _ => {}
        }
    }

    /// Write for the **Korean 8K** mapper.
    fn write_korean_8k(&mut self, addr: u16, val: u8) {
        let nb = self.num_8k_banks.max(1);
        match addr {
            0x4000 => self.korean_8k_banks[0] = (val as usize) % nb,
            0x6000 => self.korean_8k_banks[1] = (val as usize) % nb,
            0x8000 => self.korean_8k_banks[2] = (val as usize) % nb,
            0xA000 => self.korean_8k_banks[3] = (val as usize) % nb,
            0xC000..=0xFFFF => {
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
            _ => {}
        }
    }

    /// Write for the **MSX** mapper.
    fn write_msx(&mut self, addr: u16, val: u8) {
        let nb = self.num_8k_banks.max(1);
        match addr {
            0x0000 => self.msx_banks[0] = (val as usize) % nb,
            0x0001 => self.msx_banks[1] = (val as usize) % nb,
            0x0002 => self.msx_banks[2] = (val as usize) % nb,
            0x0003 => self.msx_banks[3] = (val as usize) % nb,
            0xC000..=0xFFFF => {
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
            _ => {}
        }
    }

    /// Write for the **Nemesis** mapper.
    fn write_nemesis(&mut self, addr: u16, val: u8) {
        match addr {
            0x0000 => {
                if !self.nemesis_activated {
                    // First write switches slot 0 from last bank to bank 0.
                    self.nemesis_activated = true;
                    self.sega_banks[0] = 0;
                }
            }
            0xC000..=0xFFFF => {
                let ram_addr = (addr & 0x1FFF) as usize;
                self.ram[ram_addr] = val;
                // Same rule as Sega mapper: each register updated independently.
                let nb = self.num_banks.max(1);
                match addr {
                    0xFFFC => {
                        self.cart_ram_enabled = (val & 0x08) != 0;
                        self.cart_ram_bank = ((val >> 2) & 1) as usize;
                        if self.cart_ram_enabled && self.cart_ram.is_empty() {
                            self.cart_ram.resize(CART_RAM_SIZE, 0);
                        }
                    }
                    0xFFFD => {
                        self.sega_banks[0] = (val as usize) % nb;
                    }
                    0xFFFE => {
                        self.sega_banks[1] = (val as usize) % nb;
                    }
                    0xFFFF => {
                        self.sega_banks[2] = (val as usize) % nb;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Write for the **4PAK All Action** mapper.
    fn write_fourpak(&mut self, addr: u16, val: u8) {
        let nb = self.num_banks.max(1);
        match addr {
            0x3FFE => self.sega_banks[0] = (val as usize) % nb,
            0x7FFE => self.sega_banks[1] = (val as usize) % nb,
            0xBFFE => self.sega_banks[2] = (val as usize) % nb,
            0xC000..=0xFFFF => {
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
            _ => {}
        }
    }

    /// Write for the **Janggun** mapper.
    fn write_janggun(&mut self, addr: u16, val: u8) {
        let nb = self.num_8k_banks.max(1);
        match addr {
            // $FFFE: control register (bits 6-7 = XOR for slot 2 halves)
            0xFFFE => {
                self.janggun_control = val;
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
            // $FFFF: bank for slot 2 (16 KB = 2 × 8 KB pages)
            0xFFFF => {
                let base = ((val as usize) * 2) % nb;
                self.janggun_banks[4] = base;
                self.janggun_banks[5] = (base + 1) % nb;
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
            // Individual 8K half-bank registers
            0x4000 => self.janggun_banks[2] = (val as usize) % nb,
            0x6000 => self.janggun_banks[3] = (val as usize) % nb,
            0x8000 => self.janggun_banks[4] = (val as usize) % nb,
            0xA000 => self.janggun_banks[5] = (val as usize) % nb,
            0xC000..=0xFFFD => {
                self.ram[(addr & 0x1FFF) as usize] = val;
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// MemoryZ80 trait implementation
// ---------------------------------------------------------------------------

impl SmsMemory {
    /// What the CPU would read at an address
    pub fn peek(&self, addr: u16) -> u8 {
        // When the BIOS is enabled, it overlays the cartridge ROM for all
        // addresses within the BIOS ROM's range (0x0000..bios.len()-1). Real
        // SMS BIOS ROMs are typically 8 KB or larger, so the overlay must not
        // be artificially limited to 1 KB, or reads beyond 0x03FF would fall
        // through to the cartridge ROM and corrupt BIOS execution.
        if self.is_bios_enabled() && (addr as usize) < self.bios.len() {
            return self.bios[addr as usize];
        }
        // Without the cartridge, nothing answers
        if self.memory_control & 0x40 != 0 && addr < 0xC000 {
            return 0xFF;
        }

        match self.mapper_type {
            MapperType::None => self.read_none(addr),
            MapperType::Sega => self.read_sega(addr),
            MapperType::Codemasters => self.read_codemasters(addr),
            MapperType::Korean => self.read_korean(addr),
            MapperType::Korean8k => self.read_korean_8k(addr),
            MapperType::Msx => self.read_msx(addr),
            MapperType::Nemesis => self.read_nemesis(addr),
            MapperType::FourPak => self.read_fourpak(addr),
            MapperType::Janggun => self.read_janggun(addr),
        }
    }
}

impl MemoryZ80 for SmsMemory {
    fn read(&mut self, addr: u16) -> u8 {
        self.peek(addr)
    }

    fn write(&mut self, addr: u16, val: u8) {
        match self.mapper_type {
            MapperType::None => {
                if addr >= 0xC000 {
                    self.ram[(addr & 0x1FFF) as usize] = val;
                }
            }
            MapperType::Sega => self.write_sega(addr, val),
            MapperType::Codemasters => self.write_codemasters(addr, val),
            MapperType::Korean => self.write_korean(addr, val),
            MapperType::Korean8k => self.write_korean_8k(addr, val),
            MapperType::Msx => self.write_msx(addr, val),
            MapperType::Nemesis => self.write_nemesis(addr, val),
            MapperType::FourPak => self.write_fourpak(addr, val),
            MapperType::Janggun => self.write_janggun(addr, val),
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
        // Only the lower address lines are connected
        let port = port as u8;
        let value = match port {
            // Game Gear specific: port 0x00 = Start button + region
            0x00 if self.is_game_gear => {
                // Bit 7: Start button (0 = pressed, 1 = not pressed)
                // Bit 6: Njap (0 = Japanese, 1 = overseas/export)
                // Bit 5: NNTS (0 = NTSC, 1 = PAL) – always NTSC for GG
                // Bits 4-0: unused
                0x40 | self.gg_start_button
            }
            0x01..=0x05 if self.is_game_gear => self.link_port.read(port),
            // 0x40-0x7F: V-counter (even ports) / H-counter (odd ports)
            p if (0x40..=0x7F).contains(&p) => {
                if p & 0x01 == 0 {
                    // Even port: V-counter
                    self.vdp.read_vcounter()
                } else {
                    // Odd port: H-counter
                    self.vdp.read_hcounter()
                }
            }
            // 0x80-0xBF: VDP ports (bit 0 determines data vs control)
            p if (0x80..=0xBF).contains(&p) => {
                if p & 0x01 == 0 {
                    self.vdp.read_data()
                } else {
                    self.vdp.read_status()
                }
            }
            // 0xC0-0xFF: Controller ports
            p if (0xC0..=0xFF).contains(&p) && self.memory_control & 0x04 == 0 => {
                if p & 0x01 == 0 {
                    // Port $DC: P1 buttons + P2 Up/Down
                    let value = (self.port_1() & 0x3F) | (self.controller_2 << 6);
                    self.with_pin(value, 5, 0)
                } else {
                    // Port $DD: P2 Left/Right/TL/TR + Reset + TH pins
                    // Bits 0-3: P2 Left, Right, Button1, Button2
                    // Bit 4: RESET button (active low, always 1 = not pressed)
                    // Bit 5: unused (always 1)
                    // Bits 6-7: TH of port A and B, high unless something pulls them down
                    let sees_beam = self.light_phaser.is_some_and(|phaser| phaser.sees_beam);
                    let levels = if sees_beam { 0xB0 } else { 0xF0 };
                    let value = ((self.controller_2 >> 2) & 0x0F) | levels;
                    let value = self.with_pin(value, 3, 2);
                    let value = self.with_pin(value, 6, 1);
                    self.with_pin(value, 7, 3)
                }
            }
            _ => 0xFF,
        };
        let value = match self.psg.fm_control() {
            // The unit and the controller ports pull the lines down together
            Some(control) if port == 0xF2 => value & control,
            _ => value,
        };

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!("SMS I/O: Read port ${:02X} = ${:02X}", port, value)
        });

        value
    }

    fn io_write(&mut self, port: u16, val: u8) {
        // Only the lower address lines are connected
        let port = port as u8;
        match port {
            0x01..=0x05 if self.is_game_gear => self.link_port.write(port, val),
            0x06 if self.is_game_gear => self.psg.set_stereo(val),
            // The start button cannot be written
            0x00 if self.is_game_gear => {}
            // 0x00-0x3F: Memory/IO control registers
            // SMS uses partial address decoding: even ports in this range → memory control,
            // odd ports → I/O port control.  Games typically use $3E/$3F explicitly.
            p if p <= 0x3F => {
                if p & 0x01 == 0 {
                    // Even port ($3E mirror): Memory control register
                    self.memory_control = val;
                } else {
                    // Odd port ($3F mirror): I/O port control (TH/TR direction + output)
                    // Detect TH high→low transitions to latch the VDP H-counter.
                    let (old_th_a, old_th_b) = Self::th_levels(self.io_control);
                    self.io_control = val;
                    let (new_th_a, new_th_b) = Self::th_levels(val);
                    if (old_th_a && !new_th_a) || (old_th_b && !new_th_b) {
                        self.vdp.latch_h_counter(self.cycle_in_scanline);
                    }
                }
            }
            // 0x40-0x7F: PSG write
            p if (0x40..=0x7F).contains(&p) => {
                self.psg.write(val);
            }
            // 0x80-0xBF: VDP ports
            p if (0x80..=0xBF).contains(&p) => {
                if p & 0x01 == 0 {
                    self.vdp.write_data(val);
                } else {
                    self.vdp.write_control(val);
                }
            }
            0xF0..=0xF2 => self.psg.write_fm(port, val),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::psg::SmsPsg;

    fn make_mem(rom: Vec<u8>) -> SmsMemory {
        let vdp = Vdp::new();
        let psg = SmsPsg::new();
        SmsMemory::new(rom, vdp, psg)
    }

    #[test]
    fn test_ram_read_write() {
        let mut mem = make_mem(vec![0; 0x8000]);
        mem.write(0xC000, 0x42);
        assert_eq!(mem.read(0xC000), 0x42);
        // Check RAM mirror
        assert_eq!(mem.read(0xE000), 0x42);
    }

    #[test]
    fn test_rom_read() {
        let mut rom = vec![0; 0x8000];
        rom[0x100] = 0xAB;
        let mut mem = make_mem(rom);
        assert_eq!(mem.read(0x100), 0xAB);
    }

    #[test]
    fn test_sega_banking() {
        // 128 KB ROM (8 × 16 KB banks), tagged at offset 0 of each bank.
        let mut rom = vec![0; 0x20000];
        for i in 0..8 {
            rom[i * 0x4000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Sega);

        assert_eq!(mem.read(0x0000), 0); // pinned first 1 KB
        assert_eq!(mem.read(0x4000), 1);
        assert_eq!(mem.read(0x8000), 2);

        // Switch slot 2 to bank 5 via $FFFF
        mem.write(0xFFFF, 5);
        assert_eq!(mem.read(0x8000), 5);
    }

    #[test]
    fn test_sega_first_1kb_pinned() {
        // Ensure first 1 KB is always from physical ROM start,
        // even when bank 0 is remapped.
        let mut rom = vec![0; 0x20000]; // 128 KB
        rom[0x0038] = 0xC9; // RST $38 vector: RET
                            // Put a known value at bank 3, offset $0400 within the bank
                            // (ROM[3*0x4000 + 0x0400] = ROM[0xC400])
        rom[3 * 0x4000 + 0x0400] = 0xBB;

        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Sega);

        // Remap slot 0 to bank 3
        mem.write(0xFFFD, 3);
        // First 1 KB must still be from bank 0 (pinned)
        assert_eq!(mem.read(0x0038), 0xC9);
        // $0400+ should come from bank 3
        assert_eq!(mem.read(0x0400), 0xBB);
    }

    /// Regression test for the "real BIOS boots Snail Maze instead of cartridge" bug.
    ///
    /// The real Sega BIOS initialises/clears work-RAM ($C000-$DFFF) early in its
    /// boot sequence.  That range includes the physical bytes at $DFFC-$DFFF which
    /// are the RAM mirrors of the Sega mapper registers at $FFFC-$FFFF.  On real
    /// hardware the mapper decoder only fires on writes to $FFFC-$FFFF; the
    /// primary-RAM writes at $DFFC-$DFFF update the RAM byte but do NOT change the
    /// active bank registers.  Without this fix both address ranges would reset the
    /// banks to 0 so the header check at $7FF0 mapped to ROM offset $3FF0 (bank 0)
    /// instead of $7FF0 (bank 1) and "TMR SEGA" was never found.
    #[test]
    fn test_sega_primary_ram_write_does_not_update_mapper() {
        // 128 KB ROM (8 × 16 KB banks).  Place "TMR SEGA" at offset $7FF0 as a
        // real SMS cartridge would (header in bank 1 at the canonical location).
        let mut rom = vec![0u8; 0x20000];
        let header = b"TMR SEGA";
        rom[0x7FF0..0x7FF8].copy_from_slice(header);
        // Put a different sentinel at the location the mapper would read if
        // sega_banks[1] were incorrectly reset to 0 (bank 0, offset $3FF0).
        rom[0x3FF0] = 0xDE; // NOT 'T', so if we see this the test must fail.

        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Sega);

        // Simulate BIOS clearing primary work-RAM $C000-$DFFF to 0x00.
        // This includes $DFFE which is the primary-RAM byte backing the slot-1
        // bank register.  It must NOT reset sega_banks[1] from 1 to 0.
        for addr in 0xC000u16..=0xDFFF {
            mem.write(addr, 0x00);
        }

        // After the RAM clear, bank 1 must still be mapped to slot 1 ($4000-$7FFF).
        // Reading $7FF0 must return the first byte of "TMR SEGA", not $DE.
        assert_eq!(
            mem.read(0x7FF0),
            b'T',
            "sega_banks[1] was incorrectly reset by a write to the primary-RAM \
             mirror of the mapper register ($DFFE); header check would fail"
        );
    }

    /// Companion test: writes to the dedicated mapper-register range $FFFC-$FFFF
    /// MUST still update the banks (normal game banker behaviour).
    #[test]
    fn test_sega_mapper_register_range_still_updates_banks() {
        let mut rom = vec![0u8; 0x20000]; // 128 KB
        for i in 0..8usize {
            rom[i * 0x4000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Sega);

        // Default: slot 1 → bank 1
        assert_eq!(mem.read(0x4000), 1);

        // Write to the real mapper register at $FFFE → should remap slot 1.
        mem.write(0xFFFE, 3);
        assert_eq!(
            mem.read(0x4000),
            3,
            "write to $FFFE must update sega_banks[1]"
        );
    }

    #[test]
    fn test_codemasters_banking() {
        let mut rom = vec![0; 0x20000]; // 128 KB
        for i in 0..8 {
            rom[i * 0x4000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Codemasters);

        // Default banks: 0, 1, 0
        assert_eq!(mem.read(0x0000), 0);
        assert_eq!(mem.read(0x4000), 1);
        assert_eq!(mem.read(0x8000), 0); // slot 2 defaults to bank 0 for Codemasters

        // Remap slot 2 to bank 5 via write to $8000
        mem.write(0x8000, 5);
        assert_eq!(mem.read(0x8000), 5);

        // Remap slot 0 to bank 7 via write to $0000 (no first-1 KB pinning)
        mem.write(0x0000, 7);
        assert_eq!(mem.read(0x0000), 7);
    }

    #[test]
    fn test_korean_banking() {
        let mut rom = vec![0; 0x20000]; // 128 KB
        for i in 0..8 {
            rom[i * 0x4000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Korean);

        // Slots 0 & 1 fixed
        assert_eq!(mem.read(0x0000), 0);
        assert_eq!(mem.read(0x4000), 1);
        // Default slot 2 = bank 2
        assert_eq!(mem.read(0x8000), 2);

        // Switch slot 2 via $A000
        mem.write(0xA000, 6);
        assert_eq!(mem.read(0x8000), 6);
    }

    #[test]
    fn test_korean_8k_banking() {
        let mut rom = vec![0; 0x20000]; // 128 KB = 16 × 8 KB banks
        for i in 0..16 {
            rom[i * 0x2000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Korean8k);

        // $0000 fixed
        assert_eq!(mem.read(0x0000), 0);

        // Default 8K banks [0,1,2,3]
        assert_eq!(mem.read(0x4000), 0); // bank 0
        assert_eq!(mem.read(0x6000), 1); // bank 1
        assert_eq!(mem.read(0x8000), 2); // bank 2
        assert_eq!(mem.read(0xA000), 3); // bank 3

        // Remap $8000-$9FFF to bank 10
        mem.write(0x8000, 10);
        assert_eq!(mem.read(0x8000), 10);
    }

    #[test]
    fn test_msx_banking() {
        let mut rom = vec![0; 0x20000]; // 128 KB = 16 × 8 KB banks
        for i in 0..16 {
            rom[i * 0x2000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Msx);

        // Default banks [0,1,2,3]
        assert_eq!(mem.read(0x0000), 0);
        assert_eq!(mem.read(0x2000), 1);
        assert_eq!(mem.read(0x4000), 2);
        assert_eq!(mem.read(0x6000), 3);

        // Remap $0000-$1FFF to bank 8
        mem.write(0x0000, 8);
        assert_eq!(mem.read(0x0000), 8);
    }

    #[test]
    fn test_nemesis_startup() {
        // 64 KB ROM → 4 banks.  Nemesis starts with LAST bank in slot 0.
        let mut rom = vec![0; 0x10000];
        for i in 0..4 {
            rom[i * 0x4000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Nemesis);

        // Slot 0 should show last bank (3) at $0400+
        // First 1 KB is pinned to physical ROM start (bank 0).
        assert_eq!(mem.read(0x0000), 0); // pinned
        assert_eq!(mem.read(0x4000), 1); // slot 1 = bank 1

        // After first write to $0000, slot 0 becomes bank 0.
        mem.write(0x0000, 0);
        assert!(mem.nemesis_activated);
    }

    #[test]
    fn test_fourpak_banking() {
        let mut rom = vec![0; 0x40000]; // 256 KB
        for i in 0..16 {
            rom[i * 0x4000] = i as u8;
        }
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::FourPak);

        // Switch slot 0 via $3FFE
        mem.write(0x3FFE, 5);
        assert_eq!(mem.read(0x0000), 5);

        // Switch slot 1 via $7FFE
        mem.write(0x7FFE, 8);
        assert_eq!(mem.read(0x4000), 8);

        // Switch slot 2 via $BFFE
        mem.write(0xBFFE, 12);
        assert_eq!(mem.read(0x8000), 12);
    }

    #[test]
    fn test_janggun_banking() {
        let mut rom = vec![0; 0x40000]; // 256 KB = 32 × 8 KB banks
        for i in 0..32 {
            rom[i * 0x2000] = i as u8;
        }
        let expected_raw = rom[4 * 0x2000]; // janggun_banks[4] defaults to 4
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Janggun);

        // Remap $4000-$5FFF to bank 10
        mem.write(0x4000, 10);
        assert_eq!(mem.read(0x4000), 10);

        // Enable XOR for slot 2 low ($8000-$9FFF)
        mem.write(0xFFFE, 0x40);
        // The data from the bank should be XOR 0xFF
        assert_eq!(mem.read(0x8000), expected_raw ^ 0xFF);
    }

    #[test]
    fn test_mapper_detection_small_rom() {
        let rom = vec![0; 0x8000]; // 32 KB
        assert_eq!(detect_mapper(&rom), MapperType::None);
    }

    #[test]
    fn test_mapper_detection_large_rom() {
        let rom = vec![0; 0x40000]; // 256 KB
                                    // No Codemasters checksum, no CRC match → Sega.
        assert_eq!(detect_mapper(&rom), MapperType::Sega);
    }

    #[test]
    fn test_cart_ram() {
        let rom = vec![0; 0x20000];
        let mut mem = make_mem(rom);
        mem.set_mapper_type(MapperType::Sega);

        // Enable cart RAM via $FFFC (bit 3 = 1)
        mem.write(0xFFFC, 0x08);
        // Write to cart RAM in $8000-$BFFF region
        mem.write(0x8000, 0x42);
        assert_eq!(mem.read(0x8000), 0x42);

        // Disable cart RAM
        mem.write(0xFFFC, 0x00);
        // Now reads come from ROM again, not cart RAM
        assert_ne!(mem.read(0x8000), 0x42);
    }

    #[test]
    fn test_crc32_basic() {
        // Just verify CRC32 doesn't panic and produces consistent results.
        let data = b"hello world";
        let c1 = crc32(data);
        let c2 = crc32(data);
        assert_eq!(c1, c2);
        assert_ne!(c1, 0);
    }

    #[test]
    fn test_bios_overlay_full_size() {
        // The BIOS overlay must cover the full BIOS ROM size, not just the first
        // 1 KB.  Real SMS BIOS ROMs are 8 KB; code beyond 0x03FF must come from
        // the BIOS rather than the cartridge ROM.
        let mut rom = vec![0u8; 0x8000];
        // Mark every byte of the ROM with a known sentinel so we can detect
        // accidental fall-through reads.
        rom.fill(0xCC);

        let mut mem = make_mem(rom);

        // Create an 8 KB BIOS image with distinct bytes at various offsets.
        let mut bios = vec![0xBBu8; 0x2000]; // 8 KB
        bios[0x0000] = 0x01; // first byte
        bios[0x03FF] = 0x02; // last byte of first 1 KB
        bios[0x0400] = 0x03; // first byte of second 1 KB (was broken before the fix)
        bios[0x1FFF] = 0x04; // last byte of the 8 KB BIOS

        mem.load_bios(bios);
        assert!(mem.is_bios_enabled());

        // All addresses within the 8 KB BIOS range must return BIOS data.
        assert_eq!(mem.read(0x0000), 0x01);
        assert_eq!(mem.read(0x03FF), 0x02);
        assert_eq!(mem.read(0x0400), 0x03); // this returned cartridge ROM before the fix
        assert_eq!(mem.read(0x1FFF), 0x04); // this returned cartridge ROM before the fix

        // Addresses above the BIOS range (0x2000+) must fall through to ROM/RAM.
        // The cartridge ROM was filled with 0xCC so we expect that value back.
        assert_eq!(mem.read(0x2000), 0xCC);
    }

    #[test]
    fn test_bios_overlay_disabled_after_disable() {
        // After the BIOS disables itself (port 0x3E bit 3 set to 1), the
        // cartridge ROM must be visible at 0x0000.
        let mut rom = vec![0u8; 0x8000];
        rom[0x0400] = 0xDD; // cartridge data at 0x0400

        let mut mem = make_mem(rom);

        let mut bios = vec![0xBBu8; 0x2000];
        bios[0x0400] = 0xAA; // BIOS data at 0x0400
        mem.load_bios(bios);

        // BIOS is enabled; 0x0400 should return BIOS data.
        assert_eq!(mem.read(0x0400), 0xAA);

        // Disable BIOS via port 0x3E (bit 3 = 1).
        mem.io_write(0x3E, 0x08);
        assert!(!mem.is_bios_enabled());

        // Now 0x0400 must return cartridge data.
        assert_eq!(mem.read(0x0400), 0xDD);
    }

    #[test]
    fn region_check_finds_an_export_console() {
        let mut mem = make_mem(vec![0; 0x8000]);
        for (written, levels) in [(0xFF, 0xC0), (0xF5, 0xC0), (0x55, 0x00), (0x75, 0x40)] {
            mem.io_write(0x3F, written);
            assert_eq!(mem.io_read(0xDD) & 0xC0, levels, "{written:02X}");
        }
        // TR as outputs
        mem.io_write(0x3F, 0xAA);
        assert_eq!((mem.io_read(0xDC), mem.io_read(0xDD) & 0x0F), (0xDF, 0x07));
    }

    #[test]
    fn a_falling_th_latches_the_h_counter() {
        let mut mem = make_mem(vec![0; 0x8000]);
        mem.set_cycle_in_scanline(100);
        mem.io_write(0x3F, 0xF5); // Outputs, high
        assert_eq!(mem.io_read(0x7F), 0);
        mem.io_write(0x3F, 0x55);
        assert_ne!(mem.io_read(0x7F), 0);
    }

    #[test]
    fn the_light_phaser_answers_at_the_beam() {
        let mut mem = make_mem(vec![0; 0x8000]);
        mem.light_phaser = Some(LightPhaser {
            aim: Some((100, 50)),
            trigger: true,
            ..LightPhaser::default()
        });
        assert_eq!(mem.io_read(0xDC) & 0x3F, 0x2F);
        mem.set_cycle_in_scanline(70);
        mem.run_controllers(50);
        assert_eq!(mem.io_read(0xDD) & 0x40, 0x40);
        mem.set_cycle_in_scanline(90);
        mem.run_controllers(50);
        assert_eq!(mem.io_read(0xDD) & 0x40, 0);
        // Column 120, wherever the CPU was when it was seen
        assert_eq!(mem.io_read(0x7F), 60);
        mem.set_cycle_in_scanline(200);
        mem.run_controllers(50);
        assert_eq!(mem.io_read(0xDD) & 0x40, 0x40);
    }

    #[test]
    fn port_3e_turns_the_cartridge_off() {
        let mut mem = make_mem(vec![0x12; 0x8000]);
        mem.write(0xC000, 0x34);
        mem.io_write(0x3E, 0xEB);
        assert_eq!((mem.read(0x4000), mem.read(0xC000)), (0xFF, 0x34));
        mem.io_write(0x3E, 0xAB);
        assert_eq!(mem.read(0x4000), 0x12);
        // Controller ports
        mem.io_write(0x3E, 0xAF);
        mem.set_controller_1(0);
        assert_eq!(mem.io_read(0xDC), 0xFF);
    }

    #[test]
    fn codemasters_header() {
        let mut rom = vec![0; 0x10000];
        rom[0x7FF0..0x7FF8].copy_from_slice(b"TMR SEGA");
        assert_eq!(detect_mapper(&rom), MapperType::Sega);
        rom[0x7FE6..0x7FEA].copy_from_slice(&[0x34, 0x12, 0xCC, 0xED]);
        assert_eq!(detect_mapper(&rom), MapperType::Codemasters);
        rom[0x7FE8] = 0xCD;
        assert_eq!(detect_mapper(&rom), MapperType::Sega);
        assert_eq!(detect_mapper(&rom[..0x7FE8]), MapperType::None);
    }

    #[test]
    fn copier_header_is_skipped() {
        let mut rom = vec![0xEE; 512];
        rom.resize(512 + 0x8000, 0x11);
        let mut mem = make_mem(Vec::new());
        mem.load_rom(rom);
        assert_eq!((mem.num_banks, mem.read(0)), (2, 0x11));
    }
}

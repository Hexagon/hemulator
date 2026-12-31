//! Game Boy Advance (GBA) system emulator.
//!
//! The GBA uses an ARM7TDMI CPU running at 16.78 MHz with:
//! - 32KB internal WRAM (on-chip, fast)
//! - 256KB external WRAM (on-board, slower)
//! - 1KB palette RAM
//! - 96KB VRAM
//! - 1KB OAM (Object Attribute Memory)
//! - Up to 32MB cartridge ROM
//! - 64KB cartridge SRAM (battery-backed save)
//!
//! ## Memory Map
//!
//! | Address Range       | Size   | Description                    |
//! |---------------------|--------|--------------------------------|
//! | 0x00000000-0x00003FFF | 16KB  | BIOS ROM                      |
//! | 0x02000000-0x0203FFFF | 256KB | External WRAM (on-board)       |
//! | 0x03000000-0x03007FFF | 32KB  | Internal WRAM (on-chip)        |
//! | 0x04000000-0x040003FE | 1KB   | I/O Registers                  |
//! | 0x05000000-0x050003FF | 1KB   | Palette RAM                    |
//! | 0x06000000-0x06017FFF | 96KB  | VRAM                           |
//! | 0x07000000-0x070003FF | 1KB   | OAM                            |
//! | 0x08000000-0x09FFFFFF | 32MB  | Game Pak ROM (Wait State 0)    |
//! | 0x0A000000-0x0BFFFFFF | 32MB  | Game Pak ROM (Wait State 1)    |
//! | 0x0C000000-0x0DFFFFFF | 32MB  | Game Pak ROM (Wait State 2)    |
//! | 0x0E000000-0x0E00FFFF | 64KB  | Game Pak SRAM                  |

use cartridge::SaveType;
use emu_core::media::SaveFile;
use emu_core::options::{parse, MachineOption, OptionError};
use std::borrow::Cow;
use std::cell::RefCell;

use emu_core::cpu_arm7tdmi::{Access, Arm7Tdmi, MemoryArm7};
use emu_core::debug::Debugger;
use emu_core::{types::Frame, MountKind, MountPointInfo, System};
use serde_json::Value;
use thiserror::Error;

pub mod apu;
mod bios;
pub mod cartridge;
pub mod debugger;
pub mod dma;
pub mod eeprom;
pub mod flash;
mod gpio;
pub mod ppu;
mod save_state;
#[cfg(test)]
mod smoke_tests;
pub mod timers;
mod wait_states;

#[derive(Debug, Error)]
pub enum GbaError {
    #[error("Cartridge not loaded")]
    NoCartridge,
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("The cartridge has no save memory")]
    NoSaveMemory,
}

// =============================================================================
// GBA Memory Bus
// =============================================================================

/// GBA memory bus implementing the ARM7TDMI memory interface.
///
/// Handles the full GBA memory map with mirroring and wait states.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct GbaBus {
    /// BIOS ROM (16KB) - read-only after boot, protected
    #[serde(skip)]
    bios: Vec<u8>,
    /// External WRAM (256KB) - on-board, 2 wait states
    #[serde(with = "emu_core::serde_state::blob")]
    ewram: Vec<u8>,
    /// Internal WRAM (32KB) - on-chip, 0 wait states
    #[serde(with = "emu_core::serde_state::blob")]
    iwram: Vec<u8>,
    /// I/O registers (1KB)
    #[serde(with = "emu_core::serde_state::blob")]
    io: Vec<u8>,
    /// Palette RAM (1KB) - BG and OBJ palettes
    #[serde(with = "emu_core::serde_state::blob")]
    palette: Vec<u8>,
    /// Video RAM (96KB)
    #[serde(with = "emu_core::serde_state::blob")]
    vram: Vec<u8>,
    /// Object Attribute Memory (1KB)
    #[serde(with = "emu_core::serde_state::blob")]
    oam: Vec<u8>,
    /// Cartridge ROM (up to 32MB)
    #[serde(skip)]
    rom: Vec<u8>,
    /// Cartridge SRAM (up to 64KB)
    #[serde(with = "emu_core::serde_state::blob")]
    sram: Vec<u8>,
    /// DMA controller (4 channels)
    dma: dma::Dma,
    /// Hardware timers (4 × 16-bit)
    timers: timers::Timers,
    /// EEPROM save storage (for games that use EEPROM)
    /// Wrapped in RefCell because EEPROM reads advance internal state
    /// but MemoryArm7::read_byte takes &self.
    eeprom: RefCell<eeprom::Eeprom>,
    /// Flash save storage (for games that use Flash)
    /// Wrapped in RefCell because Flash reads may update state
    /// but MemoryArm7::read_byte takes &self.
    flash: RefCell<flash::Flash>,
    /// Detected save type from cartridge header
    save_type: SaveType,
    /// Whether the ROM tells the save type. Otherwise the first write decides.
    #[serde(skip)]
    save_type_known: bool,
    /// Whether an IRQ is currently pending (IE & IF & IME)
    irq_pending: bool,
    /// Interrupt Master Enable (0x04000208)
    ime: bool,
    /// Interrupt Enable (0x04000200)
    ie: u16,
    /// Interrupt Request Flags (0x04000202)
    if_flags: u16,
    /// Controller state: GBA KEYINPUT register (active-low)
    /// Bits: 0=A, 1=B, 2=Select, 3=Start, 4=Right, 5=Left, 6=Up, 7=Down, 8=R, 9=L
    /// 0 = pressed, 1 = released. Default: 0x03FF (all released)
    keyinput: u16,
    /// Whether the KEYCNT condition held at the last check (the IRQ is edge-triggered)
    keypad_condition: bool,
    /// Dirty flags for affine reference point writes.
    /// Bit 0=BG2X, bit 1=BG2Y, bit 2=BG3X, bit 3=BG3Y.
    /// Set when the game writes to these registers; cleared after the PPU latches them.
    pub affine_ref_dirty: u8,
    /// Audio Processing Unit
    pub apu: apu::GbaApu,
    /// HALTCNT halt request - set by bus when game writes HALTCNT, consumed by CPU
    halt_requested: bool,
    /// The last instruction fetched from the BIOS. Programs read this instead
    /// of what the BIOS holds.
    #[serde(default)]
    bios_latch: u32,
    /// The last instruction fetched, which is what a read without memory gives
    #[serde(default)]
    open_bus: u32,
    #[serde(default)]
    wait_states: wait_states::WaitStates,
    /// Clock and motor of the cartridge.
    /// Not in states of version 0.0.47 and older.
    #[serde(default)]
    gpio: Option<gpio::Gpio>,
    /// Chosen by the user
    #[serde(skip)]
    sunlight: gpio::Sunlight,
}

impl std::fmt::Debug for GbaBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GbaBus")
            .field("rom_size", &self.rom.len())
            .field("dma", &self.dma)
            .field("timers", &self.timers)
            .field("ime", &self.ime)
            .field("ie", &self.ie)
            .field("if_flags", &self.if_flags)
            .finish()
    }
}

impl Default for GbaBus {
    fn default() -> Self {
        Self::new()
    }
}

impl GbaBus {
    pub fn new() -> Self {
        // Stub BIOS with essential handlers for HLE operation
        let mut bios = vec![0u8; 0x4000];

        // 0x00: Reset vector - infinite loop (B 0x00)
        Self::write_arm_word(&mut bios, 0x00, 0xEAFF_FFFE);

        // 0x08: SWI vector - just return (safety net for unhandled SWIs)
        // MOVS PC, LR restores CPSR from SPSR and returns
        Self::write_arm_word(&mut bios, 0x08, 0xE1B0_F00E);

        // 0x18: IRQ vector - branch to handler at 0x80
        // (Vectors only have room for one instruction each; FIQ is at 0x1C)
        Self::write_arm_word(&mut bios, 0x18, 0xEA00_0018); // B 0x80

        // 0x80-0x98: IRQ handler matching real GBA BIOS behavior.
        // The real BIOS IRQ handler is very simple: save registers, call
        // the game's ISR at [0x03FFFFFC], restore registers, and return.
        // The game's ISR runs in IRQ mode with interrupts disabled (I=1),
        // and is responsible for reading IE/IF, acknowledging IF, and
        // updating BIOS IF at [0x03007FF8] for IntrWait/VBlankIntrWait.
        //
        // 0x80: STMFD SP!, {R0-R3, R12, LR} — Save registers on IRQ stack
        Self::write_arm_word(&mut bios, 0x80, 0xE92D_500F);
        // 0x84: MOV R0, #0x04000000         — I/O base for address calculation
        Self::write_arm_word(&mut bios, 0x84, 0xE3A0_0301);
        // 0x88: ADD LR, PC, #0              — LR = 0x90 (return address)
        Self::write_arm_word(&mut bios, 0x88, 0xE28F_E000);
        // 0x8C: LDR PC, [R0, #-4]           — Jump to game ISR at [0x03FFFFFC]
        Self::write_arm_word(&mut bios, 0x8C, 0xE510_F004);
        // --- Game ISR returns here (0x90) ---
        // 0x90: LDMFD SP!, {R0-R3, R12, LR} — Restore registers
        Self::write_arm_word(&mut bios, 0x90, 0xE8BD_500F);
        // 0x94: SUBS PC, LR, #4             — Return from IRQ (restores CPSR)
        Self::write_arm_word(&mut bios, 0x94, 0xE25E_F004);
        // What is behind that is never executed, but programs that read the
        // BIOS after an interrupt find it, as it was fetched
        Self::write_arm_word(&mut bios, 0x9C, 0xE55E_C002);

        Self {
            bios,
            ewram: vec![0; 0x40000], // 256KB
            iwram: vec![0; 0x8000],  // 32KB
            io: vec![0; 0x400],      // 1KB
            palette: vec![0; 0x400], // 1KB
            vram: vec![0; 0x18000],  // 96KB
            oam: vec![0; 0x400],     // 1KB
            rom: Vec::new(),
            sram: vec![0xFF; 0x10000], // 64KB - 0xFF = erased/uninitialized (matches real hardware)
            dma: dma::Dma::new(),
            timers: timers::Timers::new(),
            eeprom: RefCell::new(eeprom::Eeprom::new()),
            flash: RefCell::new(flash::Flash::new(false)),
            save_type: SaveType::None,
            save_type_known: false,
            irq_pending: false,
            ime: false,
            ie: 0,
            if_flags: 0,
            keyinput: 0x03FF, // All buttons released
            keypad_condition: false,
            affine_ref_dirty: 0,
            apu: apu::GbaApu::new(),
            halt_requested: false,
            bios_latch: bios::LATCH_AFTER_START,
            open_bus: 0,
            wait_states: wait_states::WaitStates::default(),
            gpio: None,
            sunlight: Default::default(),
        }
    }

    /// Write a 32-bit ARM instruction to the BIOS buffer (little-endian)
    fn write_arm_word(bios: &mut [u8], offset: usize, word: u32) {
        bios[offset] = word as u8;
        bios[offset + 1] = (word >> 8) as u8;
        bios[offset + 2] = (word >> 16) as u8;
        bios[offset + 3] = (word >> 24) as u8;
    }

    /// Load cartridge ROM data
    pub fn load_rom(&mut self, data: &[u8]) {
        self.rom = data.to_vec();
        self.gpio = gpio::Gpio::new(data);
    }

    /// The cartridge ROM at `addr`, for instructions
    #[inline]
    fn rom_bytes<const N: usize>(&self, addr: u32) -> Option<[u8; N]> {
        if !matches!(addr >> 24, 0x08..=0x0D) {
            return None;
        }
        let offset = (addr & 0x01FF_FFFF) as usize;
        self.rom.get(offset..)?.first_chunk().copied()
    }

    /// Work with the memory that the cartridge saves to.
    fn with_save_memory<T>(&self, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        match self.save_type {
            SaveType::None => None,
            SaveType::Eeprom => Some(f(self.eeprom.borrow().data())),
            SaveType::Sram => Some(f(&self.sram[..SRAM_SIZE])),
            SaveType::Flash64K | SaveType::Flash128K => Some(f(self.flash.borrow().data())),
        }
    }

    /// Put empty save memory of `save_type` in the cartridge
    fn set_save_type(&mut self, save_type: SaveType) {
        self.save_type = save_type;
        self.sram.fill(0xFF);
        let is_128k = save_type == SaveType::Flash128K;
        self.flash = RefCell::new(flash::Flash::new(is_128k));
        self.eeprom = RefCell::new(eeprom::Eeprom::new());
    }

    /// Like [`Self::with_save_memory`], to change it
    fn with_save_memory_mut<T>(&mut self, f: impl FnOnce(&mut [u8]) -> T) -> Option<T> {
        match self.save_type {
            SaveType::None => None,
            SaveType::Eeprom => Some(f(self.eeprom.get_mut().data_mut())),
            SaveType::Sram => Some(f(&mut self.sram[..SRAM_SIZE])),
            SaveType::Flash64K | SaveType::Flash128K => Some(f(self.flash.get_mut().data_mut())),
        }
    }

    /// Continue from `state`, read from a save state, with the ROMs that are in
    /// this bus. Nothing changes unless the state fits the cartridge.
    fn restore(&mut self, mut state: GbaBus) -> Result<(), &'static str> {
        let memories = |bus: &GbaBus| {
            [
                bus.ewram.len(),
                bus.iwram.len(),
                bus.io.len(),
                bus.palette.len(),
                bus.vram.len(),
                bus.oam.len(),
                bus.sram.len(),
                bus.flash.borrow().data().len(),
            ]
        };
        // Where the ROM does not tell the save type, it shows up while running
        let other_type = self.save_type_known && state.save_type != self.save_type;
        if other_type || memories(&state) != memories(self) {
            return Err("the state is from a different cartridge");
        }
        state.save_type_known = self.save_type_known;
        state.bios = std::mem::take(&mut self.bios);
        state.rom = std::mem::take(&mut self.rom);
        state.gpio = state.gpio.or(self.gpio.take());
        state.sunlight = self.sunlight;
        *self = state;
        Ok(())
    }

    /// Start over as after the BIOS's start screen. The cartridge and what it
    /// has saved stay.
    fn power_on(&mut self) {
        let old = std::mem::take(self);
        self.gpio = old.gpio.and_then(|_| gpio::Gpio::new(&old.rom));
        self.sunlight = old.sunlight;
        self.rom = old.rom;
        self.save_type = old.save_type;
        self.save_type_known = old.save_type_known;
        self.sram = old.sram;
        self.eeprom = old.eeprom;
        self.eeprom.get_mut().reset_state();
        self.flash = old.flash;
        self.flash.get_mut().reset_state();
        self.keyinput = old.keyinput;

        bios::register_ram_reset(self, bios::ALL_REGISTERS);
        // POSTFLG: started
        self.io[0x300] = 1;
    }

    /// Clear cartridge ROM
    pub fn unload_rom(&mut self) {
        self.rom.clear();
    }

    /// Request an interrupt
    pub fn request_interrupt(&mut self, irq_bit: u16) {
        self.if_flags |= irq_bit;
        self.update_irq_line();
    }

    /// Raise the keypad IRQ when the KEYCNT condition becomes true.
    /// Games rely on this to wake up from Stop (sleep mode).
    fn update_keypad_irq(&mut self) {
        let keycnt = u16::from_le_bytes([self.io[REG_KEYCNT], self.io[REG_KEYCNT + 1]]);
        let selected = keycnt & 0x03FF;
        let pressed = !self.keyinput & selected;
        let all_required = keycnt & KEYCNT_CONDITION_AND != 0;
        let condition = keycnt & KEYCNT_IRQ_ENABLE != 0
            && pressed != 0
            && (!all_required || pressed == selected);
        if condition && !self.keypad_condition {
            self.request_interrupt(IRQ_KEYPAD);
        }
        self.keypad_condition = condition;
    }

    /// Update the aggregate IRQ pending flag
    fn update_irq_line(&mut self) {
        self.irq_pending = self.ime && (self.ie & self.if_flags) != 0;
    }

    /// Read an I/O register
    fn io_read(&self, addr: u32) -> u8 {
        let offset = (addr - 0x04000000) as usize;

        match addr {
            // DISPCNT (Display Control)
            0x04000000..=0x04000001 => self.io.get(offset).copied().unwrap_or(0),

            // DISPSTAT (Display Status) - bits 0-2 are PPU state flags
            0x04000004..=0x04000005 => self.io.get(offset).copied().unwrap_or(0),

            // VCOUNT (Vertical Counter) - current scanline
            0x04000006 => self.io.get(offset).copied().unwrap_or(0),
            0x04000007 => 0, // VCOUNT is only 8 bits

            // Sound registers (0x060-0x0A7) - includes SOUNDBIAS at 0x088
            0x04000060..=0x040000A7 => self.apu.read_register(addr),

            // DMA registers (0x040000B0-0x040000DF)
            0x040000B0..=0x040000DF => self.dma.read(addr - 0x040000B0),

            // Timer registers (0x04000100-0x0400010F)
            0x04000100..=0x0400010F => self.timers.read(addr - 0x04000100),

            // KEYINPUT (Key Status) - active-low button state
            0x04000130 => self.keyinput as u8,
            0x04000131 => (self.keyinput >> 8) as u8,

            // IE (Interrupt Enable)
            0x04000200 => self.ie as u8,
            0x04000201 => (self.ie >> 8) as u8,

            // IF (Interrupt Request Flags)
            0x04000202 => self.if_flags as u8,
            0x04000203 => (self.if_flags >> 8) as u8,

            // IME (Interrupt Master Enable)
            0x04000208 => self.ime as u8,
            0x04000209 => 0,

            // Other I/O registers
            _ => self.io.get(offset).copied().unwrap_or(0),
        }
    }

    /// Write an I/O register
    fn io_write(&mut self, addr: u32, val: u8) {
        let offset = (addr - 0x04000000) as usize;

        match addr {
            // IE (Interrupt Enable)
            0x04000200 => {
                self.ie = (self.ie & 0xFF00) | val as u16;
                self.update_irq_line();
            }
            0x04000201 => {
                self.ie = (self.ie & 0x00FF) | ((val as u16) << 8);
                self.update_irq_line();
            }

            // IF (Interrupt Flags) - writing 1 acknowledges/clears the flag
            0x04000202 => {
                self.if_flags &= !(val as u16);
                self.update_irq_line();
            }
            0x04000203 => {
                self.if_flags &= !((val as u16) << 8);
                self.update_irq_line();
            }

            // IME (Interrupt Master Enable)
            0x04000208 => {
                self.ime = val & 1 != 0;
                self.update_irq_line();
            }

            // DMA registers (0x040000B0-0x040000DF)
            0x040000B0..=0x040000DF => {
                self.dma.write(addr - 0x040000B0, val);
            }

            // Timer registers (0x04000100-0x0400010F)
            0x04000100..=0x0400010F => {
                self.timers.write(addr - 0x04000100, val);
            }

            // Sound registers (0x060-0x0A7)
            0x04000060..=0x040000A7 => {
                self.apu.write_register(addr, val);
                // Also store in I/O array for SOUNDBIAS reads
                if offset < self.io.len() {
                    self.io[offset] = val;
                }
            }

            // KEYCNT (0x04000132) - Keypad interrupt control
            0x04000132..=0x04000133 => {
                self.io[offset] = val;
                self.update_keypad_irq();
            }

            // WAITCNT: wait states of the cartridge. Bit 15 tells its type.
            0x04000204..=0x04000205 => {
                self.io[offset] = if offset == 0x205 { val & 0x5F } else { val };
                let value = u16::from_le_bytes([self.io[0x204], self.io[0x205]]);
                self.wait_states.set_waitcnt(value);
            }

            // HALTCNT (0x04000301) - Halt/Stop
            // Stop (bit 7 = 1) is treated as Halt: both wait for an enabled
            // interrupt, and games only enable the wake-up sources before Stop.
            0x04000301 => self.halt_requested = true,

            // Affine reference point registers - writing immediately updates
            // the PPU's internal reference point (they are write-only latches).
            0x04000028..=0x0400002B => {
                // BG2X
                if offset < self.io.len() {
                    self.io[offset] = val;
                }
                self.affine_ref_dirty |= 1;
            }
            0x0400002C..=0x0400002F => {
                // BG2Y
                if offset < self.io.len() {
                    self.io[offset] = val;
                }
                self.affine_ref_dirty |= 2;
            }
            0x04000038..=0x0400003B => {
                // BG3X
                if offset < self.io.len() {
                    self.io[offset] = val;
                }
                self.affine_ref_dirty |= 4;
            }
            0x0400003C..=0x0400003F => {
                // BG3Y
                if offset < self.io.len() {
                    self.io[offset] = val;
                }
                self.affine_ref_dirty |= 8;
            }

            // Other I/O registers
            _ => {
                if offset < self.io.len() {
                    self.io[offset] = val;
                }
            }
        }
    }
}

/// Where the save memory of the cartridge starts, if it is SRAM or Flash
const SAVE_MEMORY: u32 = 0x0E00_0000;

fn is_save_memory(addr: u32) -> bool {
    matches!(addr, SAVE_MEMORY..=0x0FFF_FFFF)
}

impl MemoryArm7 for GbaBus {
    #[inline]
    fn wait_states(&mut self, addr: u32, size: u32, access: Access, now: u64) -> u32 {
        self.wait_states.wait(addr, size, access, now)
    }

    fn read_byte(&self, addr: u32) -> u8 {
        match addr {
            // BIOS (0x00000000 - 0x00003FFF)
            0x00000000..=0x00003FFF => self.bios_latch.to_le_bytes()[(addr & 3) as usize],

            // External WRAM (0x02000000 - 0x0203FFFF, mirrored)
            0x02000000..=0x02FFFFFF => {
                let offset = (addr & 0x3FFFF) as usize;
                self.ewram[offset]
            }

            // Internal WRAM (0x03000000 - 0x03007FFF, mirrored)
            0x03000000..=0x03FFFFFF => {
                let offset = (addr & 0x7FFF) as usize;
                self.iwram[offset]
            }

            // I/O Registers (0x04000000 - 0x040003FE)
            0x04000000..=0x04FFFFFF => self.io_read(addr),

            // Palette RAM (0x05000000 - 0x050003FF, mirrored)
            0x05000000..=0x05FFFFFF => {
                let offset = (addr & 0x3FF) as usize;
                self.palette[offset]
            }

            // VRAM (0x06000000 - 0x06017FFF, mirrored)
            0x06000000..=0x06FFFFFF => {
                let offset = (addr & 0x1FFFF) as usize;
                // VRAM is 96KB, addresses 0x18000-0x1FFFF mirror 0x10000-0x17FFF
                let offset = if offset >= 0x18000 {
                    offset - 0x8000
                } else {
                    offset
                };
                self.vram.get(offset).copied().unwrap_or(0)
            }

            // OAM (0x07000000 - 0x070003FF, mirrored)
            0x07000000..=0x07FFFFFF => {
                let offset = (addr & 0x3FF) as usize;
                self.oam[offset]
            }

            // Cartridge ROM (0x08000000 - 0x0DFFFFFF, 3 wait state regions)
            0x08000000..=0x0DFFFFFF => {
                // Check for EEPROM access
                if self.save_type == SaveType::Eeprom
                    && eeprom::Eeprom::is_eeprom_address(addr, self.rom.len())
                {
                    return self.eeprom.borrow_mut().read_bit() as u8;
                }
                let offset = (addr & 0x01FFFFFF) as usize;
                let gpio = self
                    .gpio
                    .as_ref()
                    .filter(|_| (0xC4..0xCA).contains(&offset));
                if let Some(value) = gpio.and_then(|gpio| gpio.read(offset as u32 & !1)) {
                    value.to_le_bytes()[offset & 1]
                } else if offset < self.rom.len() {
                    self.rom[offset]
                } else {
                    // Open-bus: GBA returns (addr/2) as halfword for out-of-bounds ROM
                    let halfword = (addr >> 1) as u16;
                    if addr & 1 == 0 {
                        halfword as u8
                    } else {
                        (halfword >> 8) as u8
                    }
                }
            }

            // Cartridge SRAM / Flash (0x0E000000 - 0x0FFFFFFF, mirrored)
            SAVE_MEMORY..=0x0FFFFFFF => match self.save_type {
                SaveType::Flash64K | SaveType::Flash128K => {
                    self.flash.borrow().read((addr & 0xFFFF) as u16)
                }
                SaveType::Sram => self.sram[addr as usize % SRAM_SIZE],
                _ => 0xFF,
            },

            // Unused / open bus
            _ => self.open_bus.to_le_bytes()[(addr & 3) as usize],
        }
    }

    fn read_halfword(&self, addr: u32) -> u16 {
        // The bus to the save memory is 8 bits wide
        if is_save_memory(addr) {
            return u16::from(self.read_byte(addr)) * 0x0101;
        }
        let addr = addr & !1; // Force alignment

        // EEPROM reads: return single bit in bit 0, don't call read_byte twice
        if self.save_type == SaveType::Eeprom
            && eeprom::Eeprom::is_eeprom_address(addr, self.rom.len())
        {
            return self.eeprom.borrow_mut().read_bit();
        }

        let lo = self.read_byte(addr) as u16;
        let hi = self.read_byte(addr + 1) as u16;
        lo | (hi << 8)
    }

    fn read_word(&self, addr: u32) -> u32 {
        if is_save_memory(addr) {
            return u32::from(self.read_byte(addr)) * 0x0101_0101;
        }
        let addr = addr & !3; // Force alignment
        let b0 = self.read_byte(addr) as u32;
        let b1 = self.read_byte(addr + 1) as u32;
        let b2 = self.read_byte(addr + 2) as u32;
        let b3 = self.read_byte(addr + 3) as u32;
        b0 | (b1 << 8) | (b2 << 16) | (b3 << 24)
    }

    fn fetch_halfword(&mut self, addr: u32) -> u16 {
        let value = match self.rom_bytes(addr) {
            Some(bytes) => u16::from_le_bytes(bytes),
            None => self.read_halfword(addr),
        };
        self.open_bus = u32::from(value) * 0x0001_0001;
        value
    }

    fn fetch_word(&mut self, addr: u32) -> u32 {
        if let Some(bytes) = self.rom_bytes(addr) {
            self.open_bus = u32::from_le_bytes(bytes);
        } else if let Some(bytes) = self.bios.get(addr as usize..).and_then(<[u8]>::first_chunk) {
            self.bios_latch = u32::from_le_bytes(*bytes);
            self.open_bus = self.bios_latch;
        } else {
            self.open_bus = self.read_word(addr);
        }
        self.open_bus
    }

    fn write_byte(&mut self, addr: u32, val: u8) {
        match addr {
            // BIOS is read-only
            0x00000000..=0x00003FFF => {}

            // External WRAM
            0x02000000..=0x02FFFFFF => {
                let offset = (addr & 0x3FFFF) as usize;
                self.ewram[offset] = val;
            }

            // Internal WRAM
            0x03000000..=0x03FFFFFF => {
                let offset = (addr & 0x7FFF) as usize;
                self.iwram[offset] = val;
            }

            // I/O Registers
            0x04000000..=0x04FFFFFF => self.io_write(addr, val),

            // Palette RAM (byte writes are special: write to both bytes of halfword)
            0x05000000..=0x05FFFFFF => {
                let offset = (addr & 0x3FE) as usize; // Force halfword alignment
                self.palette[offset] = val;
                self.palette[offset + 1] = val;
            }

            // VRAM (byte writes: write to both bytes of halfword, OBJ region ignores)
            0x06000000..=0x06FFFFFF => {
                let offset = (addr & 0x1FFFF) as usize;
                let offset = if offset >= 0x18000 {
                    offset - 0x8000
                } else {
                    offset
                };
                // OBJ VRAM byte writes are ignored.
                // BG/OBJ boundary depends on display mode:
                //   Tile modes (0-2): OBJ VRAM starts at 0x10000
                //   Bitmap modes (3-5): OBJ VRAM starts at 0x14000
                let bg_mode = self.io[0] & 0x07;
                let obj_boundary = if bg_mode >= 3 { 0x14000 } else { 0x10000 };
                if offset < obj_boundary {
                    let aligned = offset & !1;
                    if aligned + 1 < self.vram.len() {
                        self.vram[aligned] = val;
                        self.vram[aligned + 1] = val;
                    }
                }
            }

            // OAM (byte writes are ignored)
            0x07000000..=0x07FFFFFF => {}

            // Cartridge ROM (writes to EEPROM address range)
            0x08000000..=0x0DFFFFFF => {
                if self.save_type == SaveType::Eeprom
                    && eeprom::Eeprom::is_eeprom_address(addr, self.rom.len())
                {
                    self.eeprom.borrow_mut().write_bit(val as u16);
                }
            }

            // Cartridge SRAM / Flash
            SAVE_MEMORY..=0x0FFFFFFF => {
                let offset = addr as u16;
                if self.save_type == SaveType::None {
                    self.save_type = SaveType::from_first_write(offset, val);
                }
                match self.save_type {
                    SaveType::Flash64K | SaveType::Flash128K => {
                        self.flash.borrow_mut().write(offset, val);
                    }
                    SaveType::Sram => self.sram[offset as usize % SRAM_SIZE] = val,
                    _ => {}
                }
            }

            _ => {}
        }
    }

    fn write_halfword(&mut self, addr: u32, val: u16) {
        if is_save_memory(addr) {
            // Only one byte fits through its bus: the one for this address
            return self.write_byte(addr, val.to_le_bytes()[(addr & 1) as usize]);
        }
        let addr = addr & !1;
        match addr {
            // Palette RAM - halfword writes work normally (no byte-doubling)
            0x05000000..=0x05FFFFFF => {
                let offset = (addr & 0x3FF) as usize;
                if offset + 1 < self.palette.len() {
                    self.palette[offset] = val as u8;
                    self.palette[offset + 1] = (val >> 8) as u8;
                }
            }
            // VRAM - halfword writes work normally (no byte-doubling)
            0x06000000..=0x06FFFFFF => {
                let offset = (addr & 0x1FFFF) as usize;
                let offset = if offset >= 0x18000 {
                    offset - 0x8000
                } else {
                    offset
                };
                if offset + 1 < self.vram.len() {
                    self.vram[offset] = val as u8;
                    self.vram[offset + 1] = (val >> 8) as u8;
                }
            }
            // OAM - halfword writes work normally (not ignored like byte writes)
            0x07000000..=0x07FFFFFF => {
                let offset = (addr & 0x3FF) as usize;
                if offset + 1 < self.oam.len() {
                    self.oam[offset] = val as u8;
                    self.oam[offset + 1] = (val >> 8) as u8;
                }
            }
            // Everything else goes through write_byte (safe for non-special regions)
            _ => {
                // EEPROM writes: single bit per transfer, don't split into two write_byte calls
                if self.save_type == SaveType::Eeprom
                    && eeprom::Eeprom::is_eeprom_address(addr, self.rom.len())
                {
                    self.eeprom.borrow_mut().write_bit(val);
                    return;
                }
                if let (0x0800_00C4..=0x0800_00C8, Some(gpio)) = (addr, &mut self.gpio) {
                    gpio.write(addr & 0xFF, val, self.sunlight);
                    return;
                }
                self.write_byte(addr, val as u8);
                self.write_byte(addr + 1, (val >> 8) as u8);
            }
        }
    }

    fn write_word(&mut self, addr: u32, val: u32) {
        if is_save_memory(addr) {
            return self.write_byte(addr, val.to_le_bytes()[(addr & 3) as usize]);
        }
        let addr = addr & !3;
        match addr {
            // Palette RAM - word writes work normally
            0x05000000..=0x05FFFFFF => {
                let offset = (addr & 0x3FF) as usize;
                if offset + 3 < self.palette.len() {
                    self.palette[offset] = val as u8;
                    self.palette[offset + 1] = (val >> 8) as u8;
                    self.palette[offset + 2] = (val >> 16) as u8;
                    self.palette[offset + 3] = (val >> 24) as u8;
                }
            }
            // VRAM - word writes work normally
            0x06000000..=0x06FFFFFF => {
                let offset = (addr & 0x1FFFF) as usize;
                let offset = if offset >= 0x18000 {
                    offset - 0x8000
                } else {
                    offset
                };
                if offset + 3 < self.vram.len() {
                    self.vram[offset] = val as u8;
                    self.vram[offset + 1] = (val >> 8) as u8;
                    self.vram[offset + 2] = (val >> 16) as u8;
                    self.vram[offset + 3] = (val >> 24) as u8;
                }
            }
            // OAM - word writes work normally
            0x07000000..=0x07FFFFFF => {
                let offset = (addr & 0x3FF) as usize;
                if offset + 3 < self.oam.len() {
                    self.oam[offset] = val as u8;
                    self.oam[offset + 1] = (val >> 8) as u8;
                    self.oam[offset + 2] = (val >> 16) as u8;
                    self.oam[offset + 3] = (val >> 24) as u8;
                }
            }
            // DMA Sound FIFOs - word writes are the normal DMA path
            0x040000A0 | 0x040000A4 => {
                self.apu.write_fifo_word(addr, val);
            }
            // Everything else goes through write_byte
            _ => {
                self.write_byte(addr, val as u8);
                self.write_byte(addr + 1, (val >> 8) as u8);
                self.write_byte(addr + 2, (val >> 16) as u8);
                self.write_byte(addr + 3, (val >> 24) as u8);
            }
        }
    }

    fn irq_pending(&self) -> bool {
        self.irq_pending
    }

    fn halt_irq_pending(&self) -> bool {
        // HALT wakes when (IE & IF) != 0, regardless of IME
        (self.ie & self.if_flags) != 0
    }

    fn pre_irq_acknowledge(&mut self) {
        // Update BIOS IF at 0x03007FF8 so IntrWait/VBlankIntrWait can detect
        // which interrupts have fired. We do NOT clear hardware IF here because
        // the game's ISR reads IF directly to determine which interrupt fired
        // and acknowledges it itself.
        let acknowledged = self.ie & self.if_flags;
        if acknowledged != 0 {
            // Update BIOS IF at IWRAM offset 0x7FF8 (address 0x03007FF8)
            let bios_if = u16::from_le_bytes([self.iwram[0x7FF8], self.iwram[0x7FF9]]);
            let new_bios_if = bios_if | acknowledged;
            self.iwram[0x7FF8] = new_bios_if as u8;
            self.iwram[0x7FF9] = (new_bios_if >> 8) as u8;
        }
    }

    fn software_interrupt(cpu: &mut Arm7Tdmi<Self>, number: u32) -> bool {
        bios::call(cpu, number)
    }

    fn take_awaited_interrupts(&mut self, flags: u16) -> bool {
        let occurred = self.read_halfword(bios::INTERRUPT_FLAGS);
        self.write_halfword(bios::INTERRUPT_FLAGS, occurred & !flags);
        occurred & flags != 0
    }

    fn take_halt_request(&mut self) -> bool {
        let req = self.halt_requested;
        self.halt_requested = false;
        req
    }
}

// =============================================================================
// GBA System
// =============================================================================

/// GBA clock speed: 16.78 MHz (2^24 Hz = 16,777,216 Hz)
#[allow(dead_code)] // Used for reference timing calculations
const CPU_FREQ: u64 = 16_777_216;

/// Cycles per scanline: 1232 (280896 cycles/frame ÷ 228 scanlines)
const CYCLES_PER_SCANLINE: u64 = 1232;

/// Cycle within a scanline where HBlank begins (after 1006 cycles of draw)
const HBLANK_START: u64 = 1006;

/// Visible scanlines: 160
const VISIBLE_SCANLINES: u32 = 160;

/// Total scanlines per frame: 228 (160 visible + 68 VBlank)
const TOTAL_SCANLINES: u32 = 228;

/// Cycles per frame: 280896
const CYCLES_PER_FRAME: u64 = CYCLES_PER_SCANLINE * TOTAL_SCANLINES as u64;

// I/O register offsets
const REG_DISPSTAT: usize = 0x004;
const REG_VCOUNT: usize = 0x006;
const REG_KEYCNT: usize = 0x132;

// DISPSTAT bits
const DISPSTAT_VBLANK: u8 = 1 << 0;
const DISPSTAT_HBLANK: u8 = 1 << 1;
const DISPSTAT_VCOUNT_MATCH: u8 = 1 << 2;
const DISPSTAT_VBLANK_IRQ: u8 = 1 << 3;
const DISPSTAT_HBLANK_IRQ: u8 = 1 << 4;
const DISPSTAT_VCOUNT_IRQ: u8 = 1 << 5;

// IRQ bits
const IRQ_VBLANK: u16 = 1 << 0;
const IRQ_HBLANK: u16 = 1 << 1;
const IRQ_VCOUNT: u16 = 1 << 2;
const IRQ_KEYPAD: u16 = 1 << 12;

// KEYCNT bits
const KEYCNT_IRQ_ENABLE: u16 = 1 << 14;
const KEYCNT_CONDITION_AND: u16 = 1 << 15;

/// Tile viewer data for debugging GBA PPU graphics.
///
/// Contains VRAM, palette RAM, OAM, and PPU state for visualization in the inspector.
#[derive(Debug, Clone)]
pub struct TileViewerData {
    /// VRAM data - 96KB (tile data and tilemaps)
    pub vram: Vec<u8>,
    /// Palette RAM - 1KB (512 colors: 256 BG + 256 OBJ, each 15-bit BGR)
    pub palette_ram: Vec<u8>,
    /// OAM data - 1KB (128 sprites × 8 bytes)
    pub oam: Vec<u8>,
    /// Converted master palette for display (512 colors as RGBA)
    pub master_palette: Vec<u32>,

    // PPU state registers
    /// DISPCNT - Display Control
    pub dispcnt: u16,
    /// BG0CNT - BG0 Control
    pub bg0cnt: u16,
    /// BG1CNT - BG1 Control
    pub bg1cnt: u16,
    /// BG2CNT - BG2 Control
    pub bg2cnt: u16,
    /// BG3CNT - BG3 Control
    pub bg3cnt: u16,
    /// BG scroll offsets (X and Y for each BG layer)
    pub bg_scroll: [(u16, u16); 4],
    /// BLDCNT - Color Special Effects Selection
    pub bldcnt: u16,
    /// BLDALPHA - Alpha Blending Coefficients
    pub bldalpha: u16,
}

/// Mount point of the save file of a cartridge with a battery
pub const SAVE_RAM: &str = "SaveRam";

/// Bytes of SRAM on a cartridge
const SRAM_SIZE: usize = 0x8000;

pub struct GbaSystem {
    save_file: SaveFile,
    cpu: Arm7Tdmi<GbaBus>,
    ppu: ppu::Ppu,
    total_cycles: u64,
    /// Where the current frame ends, in `total_cycles`
    frame_end: u64,
    scanline: u32,
    scanline_cycles: u64,
    /// Whether HBlank events (IRQ, DMA, flag) have been triggered for the current scanline
    hblank_triggered: bool,
    /// Parsed cartridge header (set on mount)
    header: Option<cartridge::GbaCartridgeHeader>,
    /// Instruction tracer for debugging
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for debugging
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl std::fmt::Debug for GbaSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GbaSystem")
            .field("total_cycles", &self.total_cycles)
            .field("scanline", &self.scanline)
            .field("ppu", &self.ppu)
            .field("header", &self.header)
            .finish()
    }
}

impl Default for GbaSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl GbaSystem {
    pub fn new() -> Self {
        let bus = GbaBus::new();
        let cpu = Arm7Tdmi::new(bus);

        Self {
            save_file: SaveFile::default(),
            cpu,
            ppu: ppu::Ppu::new(),
            total_cycles: 0,
            frame_end: 0,
            scanline: 0,
            scanline_cycles: 0,
            hblank_triggered: false,
            header: None,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    /// Set the controller button state.
    ///
    /// The input `state` uses the standard frontend format:
    /// - Bit 0: A, Bit 1: B, Bit 2: Select, Bit 3: Start
    /// - Bit 4: Right, Bit 5: Left, Bit 6: Up, Bit 7: Down
    /// - Bit 8: R, Bit 9: L
    ///
    /// Active-high (1 = pressed). This is converted to GBA's active-low KEYINPUT format.
    pub fn set_controller(&mut self, state: u16) {
        // GBA KEYINPUT format (active-low: 0 = pressed, 1 = released):
        // Bit 0: A, Bit 1: B, Bit 2: Select, Bit 3: Start
        // Bit 4: Right, Bit 5: Left, Bit 6: Up, Bit 7: Down
        // Bit 8: R, Bit 9: L
        //
        // Frontend format uses the same bit layout but active-high.
        // So we just invert and mask to 10 bits.
        self.cpu.memory.keyinput = (!state) & 0x03FF;
        self.cpu.memory.update_keypad_irq();
    }

    /// The motor of the cartridge shook the console during the last frame.
    pub fn has_rumbled(&self) -> bool {
        let gpio = self.cpu.memory.gpio.as_ref();
        gpio.is_some_and(gpio::Gpio::has_rumbled)
    }

    /// Check if a ROM is loaded
    fn has_rom(&self) -> bool {
        !self.cpu.memory.rom.is_empty()
    }

    /// Get the parsed cartridge header (if a ROM is loaded)
    pub fn cartridge_header(&self) -> Option<&cartridge::GbaCartridgeHeader> {
        self.header.as_ref()
    }

    /// Get the loaded ROM size in bytes
    pub fn rom_size(&self) -> usize {
        self.cpu.memory.rom.len()
    }

    /// Generate audio samples for the last frame.
    ///
    /// Returns interleaved stereo i16 samples at 44,100 Hz.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.cpu.memory.apu.take_samples(count)
    }

    /// Get tile viewer data for debugging PPU graphics.
    ///
    /// Provides VRAM, palette RAM, OAM, and PPU state for the inspector.
    pub fn get_tile_viewer_data(&self) -> TileViewerData {
        // Helper to read 16-bit I/O register
        let read_io_u16 = |offset: usize| -> u16 {
            if offset + 1 < self.cpu.memory.io.len() {
                u16::from_le_bytes([self.cpu.memory.io[offset], self.cpu.memory.io[offset + 1]])
            } else {
                0
            }
        };

        // Convert 15-bit BGR palette to 32-bit RGBA for display
        let convert_palette = |pal_ram: &[u8]| -> Vec<u32> {
            let mut result = Vec::with_capacity(512);
            for i in 0..512 {
                let offset = i * 2;
                if offset + 1 < pal_ram.len() {
                    let bgr555 = u16::from_le_bytes([pal_ram[offset], pal_ram[offset + 1]]);
                    let r = ((bgr555 & 0x1F) << 3) as u32;
                    let g = (((bgr555 >> 5) & 0x1F) << 3) as u32;
                    let b = (((bgr555 >> 10) & 0x1F) << 3) as u32;
                    result.push(0xFF00_0000 | (r << 16) | (g << 8) | b);
                } else {
                    result.push(0xFF00_0000); // Black
                }
            }
            result
        };

        // Read BG scroll offsets
        let bg_scroll = [
            (read_io_u16(0x010), read_io_u16(0x012)), // BG0HOFS, BG0VOFS
            (read_io_u16(0x014), read_io_u16(0x016)), // BG1HOFS, BG1VOFS
            (read_io_u16(0x018), read_io_u16(0x01A)), // BG2HOFS, BG2VOFS
            (read_io_u16(0x01C), read_io_u16(0x01E)), // BG3HOFS, BG3VOFS
        ];

        TileViewerData {
            vram: self.cpu.memory.vram.clone(),
            palette_ram: self.cpu.memory.palette.clone(),
            oam: self.cpu.memory.oam.clone(),
            master_palette: convert_palette(&self.cpu.memory.palette),
            dispcnt: read_io_u16(0x000),
            bg0cnt: read_io_u16(0x008),
            bg1cnt: read_io_u16(0x00A),
            bg2cnt: read_io_u16(0x00C),
            bg3cnt: read_io_u16(0x00E),
            bg_scroll,
            bldcnt: read_io_u16(0x050),
            bldalpha: read_io_u16(0x052),
        }
    }

    /// Execute any pending DMA transfers.
    ///
    /// DMA transfers read/write through the memory bus, bypassing I/O register
    /// side effects for DMA source/dest registers themselves.
    /// Returns the number of CPU cycles consumed by the DMA.
    fn execute_dma(&mut self) -> u64 {
        if !self.cpu.memory.dma.is_transferring() {
            return 0;
        }

        // Detect EEPROM size from DMA3 transfers targeting EEPROM addresses
        if self.cpu.memory.save_type == SaveType::Eeprom {
            if let Some((word_count, dst_addr)) = self.cpu.memory.dma.dma3_transfer_info() {
                if eeprom::Eeprom::is_eeprom_address(dst_addr, self.cpu.memory.rom.len()) {
                    self.cpu
                        .memory
                        .eeprom
                        .borrow_mut()
                        .detect_size_from_dma(word_count);
                }
            }
        }

        // Take DMA out to avoid borrow conflicts between DMA and bus
        let mut dma = std::mem::take(&mut self.cpu.memory.dma);

        let (cycles, irq_bits) = dma.execute_with_bus(&mut self.cpu.memory);

        // Put DMA back
        self.cpu.memory.dma = dma;

        if irq_bits != 0 {
            self.cpu.memory.request_interrupt(irq_bits);
        }

        cycles
    }

    /// Let time pass for everything beside the CPU: the picture, the timers and
    /// the sound. All of them go on while a DMA transfer stops the CPU.
    ///
    /// Games restart the sound DMA after a fixed number of frames, and count on
    /// the timer having asked for exactly one buffer of samples by then.
    fn advance(&mut self, cycles: u64) {
        let mut left = cycles;
        let mut sound_dma_cycles = 0;
        while left > 0 {
            // Up to the next sample of the FIFOs, which is due at that moment
            let part = match self.cpu.memory.timers.cycles_until_overflow() {
                0 => left,
                until_overflow => left.min(until_overflow),
            };
            left -= part;
            self.total_cycles += part;
            self.scanline_cycles += part;
            self.cpu.memory.apu.tick(part as u32);

            let timer_irqs = self.cpu.memory.timers.tick(part as u32);
            if timer_irqs != 0 {
                self.cpu.memory.request_interrupt(timer_irqs);
            }

            let mut refill = 0;
            for timer in 0..2u8 {
                for _ in 0..self.cpu.memory.timers.last_overflows[timer as usize] {
                    refill |= self.cpu.memory.apu.on_timer_overflow(timer);
                }
            }
            if refill != 0 {
                self.cpu.memory.dma.request_fifo_refill(refill);
                // A timer can ask faster than the DMA delivers. The rest waits then,
                // so that the CPU gets its turn.
                if sound_dma_cycles < CYCLES_PER_SCANLINE {
                    let dma_cycles = self.execute_dma();
                    sound_dma_cycles += dma_cycles;
                    left += dma_cycles;
                }
            }
        }
    }

    /// Update DISPSTAT and VCOUNT I/O registers for current scanline and dot position.
    /// Called after every CPU step to keep display status accurate for polling games.
    fn update_display_status(&mut self) {
        // VCOUNT register
        self.cpu.memory.io[REG_VCOUNT] = self.scanline as u8;

        // DISPSTAT register - preserve enable bits (bits 3-5) and VCount target (byte 1)
        let dispstat = self.cpu.memory.io[REG_DISPSTAT];
        let vcount_target = self.cpu.memory.io[REG_DISPSTAT + 1];

        // The flag is already clear on the last line of the frame (227)
        let in_vblank = (VISIBLE_SCANLINES..TOTAL_SCANLINES - 1).contains(&self.scanline);
        let in_hblank = self.scanline_cycles >= HBLANK_START;
        let vcount_match = self.scanline as u8 == vcount_target;

        // Clear status bits (0-2) but preserve enable bits (3-5)
        let mut new_dispstat =
            dispstat & !(DISPSTAT_VBLANK | DISPSTAT_HBLANK | DISPSTAT_VCOUNT_MATCH);
        if in_vblank {
            new_dispstat |= DISPSTAT_VBLANK;
        }
        if in_hblank {
            new_dispstat |= DISPSTAT_HBLANK;
        }
        if vcount_match {
            new_dispstat |= DISPSTAT_VCOUNT_MATCH;
        }
        self.cpu.memory.io[REG_DISPSTAT] = new_dispstat;
    }
}

impl System for GbaSystem {
    type Error = GbaError;

    fn frame_rate_hz(&self) -> f64 {
        emu_core::apu::TimingMode::Gba.cpu_clock_hz() / CYCLES_PER_FRAME as f64
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "ARM7TDMI", Interpreter),
            C::lle("Video", "PPU"),
            C::lle("Audio", "APU + DMA sound"),
            C::hle("BIOS", "GBA BIOS")
                .with_note("built-in: BIOS calls (SWI) implemented by the emulator"),
        ])
    }

    fn reset(&mut self) {
        self.cpu.reset();
        self.cpu.memory.power_on();
        bios::start_program(&mut self.cpu, bios::CARTRIDGE);
        self.ppu.reset();
        self.total_cycles = 0;
        self.frame_end = 0;
        self.scanline = 0;
        self.scanline_cycles = 0;
        self.hblank_triggered = false;
        // header is preserved across resets (only cleared on unmount)
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        if !self.has_rom() {
            return Err(GbaError::NoCartridge);
        }

        // Run CPU for one frame's worth of cycles, or the rest of a frame that
        // a breakpoint stopped
        if let Some(gpio) = &mut self.cpu.memory.gpio {
            gpio.start_frame();
        }
        if self.total_cycles >= self.frame_end {
            self.frame_end = self.total_cycles + CYCLES_PER_FRAME;
        }
        let frame_end = self.frame_end;

        while self.total_cycles < frame_end {
            // Execute one CPU instruction (or advance halted cycles)
            let pc_before = self.cpu.pc();
            if self.breakpoint_manager.is_armed() {
                use emu_core::cpu_arm7tdmi::MemoryArm7;
                // A halted CPU does not execute it until it wakes up
                let is_waiting = self.cpu.halted && !self.cpu.memory.halt_irq_pending();
                if !is_waiting && self.breakpoint_manager.stops_at(pc_before) {
                    break;
                }
            }
            let mut cycles = if self.breakpoint_manager.watches_data() {
                self.cpu.step_watched(&mut self.breakpoint_manager)
            } else {
                self.cpu.step()
            } as u64;

            // Fast-forward halted CPU: batch multiple idle cycles together
            // When halted (step returns 1), advance to the nearest event boundary
            // instead of looping one cycle at a time.
            if cycles == 1 && self.cpu.halted {
                // Calculate cycles until next scanline event
                let cycles_to_hblank =
                    if !self.hblank_triggered && self.scanline_cycles < HBLANK_START {
                        HBLANK_START - self.scanline_cycles
                    } else {
                        u64::MAX
                    };
                let cycles_to_scanline_end = CYCLES_PER_SCANLINE - self.scanline_cycles;
                let cycles_to_frame_end = frame_end.saturating_sub(self.total_cycles);

                let mut batch = cycles_to_hblank
                    .min(cycles_to_scanline_end)
                    .min(cycles_to_frame_end);

                // Also limit by next timer overflow to keep FIFO fed accurately
                let timer_batch = self.cpu.memory.timers.cycles_until_overflow();
                if timer_batch > 0 {
                    batch = batch.min(timer_batch);
                }

                // Ensure at least 1 cycle
                cycles = batch.max(1);
            }

            // Record instruction if tracing is enabled
            if self.instruction_tracer.is_enabled() {
                if let Some(instr) = self.disassemble_instruction(pc_before) {
                    let cpu_state = self.get_cpu_state();
                    self.instruction_tracer.trace(instr, cpu_state);
                }

                if self.instruction_tracer.history_size()
                    >= self.instruction_tracer.get_max_history()
                {
                    // Prevent long-running traces from stalling the UI.
                    self.instruction_tracer.set_enabled(false);
                }
            }

            self.advance(cycles);

            // Execute any other pending DMA transfers (immediate or queued)
            if self.cpu.memory.dma.is_transferring() {
                let dma_cycles = self.execute_dma();
                self.advance(dma_cycles);
            }

            // Update DISPSTAT flags after every CPU step so polling games
            // see accurate HBlank/VBlank/VCount status.
            self.update_display_status();

            // HBlank start: fires once per scanline when we cross cycle 1006
            if self.scanline_cycles >= HBLANK_START && !self.hblank_triggered {
                self.hblank_triggered = true;

                // Fire HBlank IRQ if enabled
                let dispstat = self.cpu.memory.io[REG_DISPSTAT];
                if dispstat & DISPSTAT_HBLANK_IRQ != 0 {
                    self.cpu.memory.request_interrupt(IRQ_HBLANK);
                }

                if self.scanline < VISIBLE_SCANLINES {
                    // Apply any pending affine reference point writes
                    // (from CPU or DMA during the draw period)
                    let dirty = self.cpu.memory.affine_ref_dirty;
                    if dirty != 0 {
                        self.ppu.apply_affine_ref_writes(&self.cpu.memory.io, dirty);
                        self.cpu.memory.affine_ref_dirty = 0;
                    }

                    // Render this scanline before entering HBlank
                    self.ppu.render_scanline(
                        self.scanline,
                        &self.cpu.memory.io,
                        &self.cpu.memory.palette,
                        &self.cpu.memory.vram,
                        &self.cpu.memory.oam,
                    );

                    // Trigger HBlank DMA (only during visible scanlines)
                    self.cpu
                        .memory
                        .dma
                        .notify_timing(dma::DmaStartTiming::HBlank);
                    let dma_cycles = self.execute_dma();
                    self.advance(dma_cycles);
                }
            }

            // Scanline boundary: advance to next scanline
            if self.scanline_cycles >= CYCLES_PER_SCANLINE {
                self.scanline_cycles -= CYCLES_PER_SCANLINE;
                self.hblank_triggered = false;

                // Advance to next scanline
                self.scanline += 1;

                // VBlank start (scanline 160)
                if self.scanline == VISIBLE_SCANLINES {
                    self.ppu.on_vblank(&self.cpu.memory.io);
                    self.cpu.memory.affine_ref_dirty = 0; // VBlank latch overrides pending writes

                    // VBlank IRQ
                    let dispstat = self.cpu.memory.io[REG_DISPSTAT];
                    if dispstat & DISPSTAT_VBLANK_IRQ != 0 {
                        self.cpu.memory.request_interrupt(IRQ_VBLANK);
                    }

                    // Trigger VBlank DMA
                    self.cpu
                        .memory
                        .dma
                        .notify_timing(dma::DmaStartTiming::VBlank);
                    let dma_cycles = self.execute_dma();
                    self.advance(dma_cycles);
                }

                // Frame wrap
                if self.scanline >= TOTAL_SCANLINES {
                    self.scanline = 0;
                    // Re-latch affine registers at frame start
                    self.ppu.latch_affine_registers(&self.cpu.memory.io);
                    self.cpu.memory.affine_ref_dirty = 0;
                }

                // VCount match IRQ
                let vcount_target = self.cpu.memory.io[REG_DISPSTAT + 1];
                let dispstat = self.cpu.memory.io[REG_DISPSTAT];
                if self.scanline as u8 == vcount_target && dispstat & DISPSTAT_VCOUNT_IRQ != 0 {
                    self.cpu.memory.request_interrupt(IRQ_VCOUNT);
                }

                // Update display registers for the new scanline
                self.update_display_status();
            }
        }

        Ok(self.ppu.clone_frame())
    }

    fn save_state(&self) -> Value {
        save_state::save(self).unwrap_or_default()
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        save_state::load(self, v)
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let sunlight = self.cpu.memory.sunlight;
        vec![MachineOption::new("sunlight", "Sunlight", sunlight).per_game()]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "sunlight" => self.cpu.memory.sunlight = parse(id, value)?,
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: vec!["gba".to_string(), "agb".to_string()],
                required: true,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "Save RAM".to_string(),
                extensions: vec!["sav".to_string(), "srm".to_string()],
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "Cartridge" => {
                // Parse cartridge header before loading
                self.header = cartridge::GbaCartridgeHeader::from_bytes(data);

                let save_type = self.header.as_ref().map_or(SaveType::None, |h| h.save_type);
                self.cpu.memory.save_type_known = save_type != SaveType::None;
                self.cpu.memory.set_save_type(save_type);

                self.save_file.detach();
                self.cpu.memory.load_rom(data);
                self.reset();

                Ok(())
            }
            SAVE_RAM => {
                let file = &mut self.save_file;
                let memory = &mut self.cpu.memory;
                if memory.rom.is_empty() {
                    return Err(GbaError::NoSaveMemory);
                }
                if memory.save_type == SaveType::None {
                    memory.set_save_type(SaveType::from_file_size(data.len()));
                }
                memory
                    .with_save_memory_mut(|ram| file.attach(ram, data))
                    // A file for what the game may write later
                    .unwrap_or_else(|| file.attach(&mut [], data));
                Ok(())
            }
            _ => Err(GbaError::InvalidMountPoint(mount_point_id.to_string())),
        }
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "Cartridge" => {
                self.cpu.memory.unload_rom();
                self.save_file.detach();
                self.header = None;
                Ok(())
            }
            SAVE_RAM => {
                self.save_file.detach();
                Ok(())
            }
            _ => Err(GbaError::InvalidMountPoint(mount_point_id.to_string())),
        }
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "Cartridge" => !self.cpu.memory.rom.is_empty(),
            SAVE_RAM => self.save_file.is_attached(),
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        let memory = &self.cpu.memory;
        // Without a known type the game may still turn out to save something
        let may_save = memory.save_type != SaveType::None || !memory.save_type_known;
        (!memory.rom.is_empty() && may_save).then_some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        if mount_point_id != SAVE_RAM {
            return None;
        }
        let outdated = |ram: &[u8]| self.save_file.is_outdated(ram).then(|| ram.to_vec());
        let ram = self.cpu.memory.with_save_memory(outdated)?;
        ram.map(Cow::Owned)
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == SAVE_RAM {
            let file = &mut self.save_file;
            let memory = &self.cpu.memory;
            memory.with_save_memory(|ram| file.mark_saved(ram));
        }
    }

    fn get_total_cycles(&self) -> u64 {
        self.total_cycles
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_memory_is_saved() {
        let machine = |library: &[u8]| {
            let mut rom = vec![0u8; 0x400];
            rom[0x200..0x200 + library.len()].copy_from_slice(library);
            let mut sys = GbaSystem::new();
            sys.mount("Cartridge", &rom).unwrap();
            sys
        };
        let libraries: [&[u8]; 5] = [
            b"", // found out from the first write
            b"SRAM_V113",
            b"SRAM_F_V102",
            b"FLASH512_V131",
            b"FLASH1M_V103",
        ];
        for library in libraries {
            let write = |sys: &mut GbaSystem, val| {
                let bus = &mut sys.cpu.memory;
                if !matches!(bus.save_type, SaveType::Sram) {
                    // Erase the sector, then program one byte
                    for (addr, val) in [
                        (0x5555, 0xAA),
                        (0x2AAA, 0x55),
                        (0x5555, 0x80),
                        (0x5555, 0xAA),
                        (0x2AAA, 0x55),
                        (0x0000, 0x30),
                        (0x5555, 0xAA),
                        (0x2AAA, 0x55),
                        (0x5555, 0xA0),
                    ] {
                        bus.write_byte(0x0E00_0000 + addr, val);
                    }
                }
                bus.write_byte(0x0E00_0123, val);
            };
            emu_core::state_check::check_save_file(|| machine(library), write)
                .unwrap_or_else(|e| panic!("{}: {e}", String::from_utf8_lossy(library)));
        }
        let write = |sys: &mut GbaSystem, val| {
            sys.cpu.memory.eeprom.get_mut().data_mut()[3] = val;
        };
        emu_core::state_check::check_save_file(|| machine(b"EEPROM_V120"), write).unwrap();

        // Another game does not get what the last one had in its RAM.
        let mut sys = machine(b"SRAM_V113");
        sys.mount(SAVE_RAM, &[1; 0x8000]).unwrap();
        let rom = sys.cpu.memory.rom.clone();
        sys.mount("Cartridge", &rom).unwrap();
        assert!(!sys.is_mounted(SAVE_RAM));
        assert_eq!(sys.cpu.memory.sram[0], 0xFF);
    }

    const KEY_A: u16 = 1 << 0;
    const KEY_START: u16 = 1 << 3;

    #[test]
    fn keypad_irq_any_key_fires_once_per_press() {
        let mut sys = GbaSystem::new();
        sys.cpu
            .memory
            .write_halfword(0x0400_0132, KEYCNT_IRQ_ENABLE | KEY_A | KEY_START);
        assert_eq!(sys.cpu.memory.if_flags, 0);

        sys.set_controller(KEY_A);
        assert_eq!(sys.cpu.memory.if_flags, IRQ_KEYPAD);

        // Acknowledge; holding the key must not fire again
        sys.cpu.memory.write_halfword(0x0400_0202, IRQ_KEYPAD);
        sys.set_controller(KEY_A);
        assert_eq!(sys.cpu.memory.if_flags, 0);
    }

    #[test]
    fn keypad_irq_and_condition_needs_all_keys() {
        let mut sys = GbaSystem::new();
        sys.cpu.memory.write_halfword(
            0x0400_0132,
            KEYCNT_IRQ_ENABLE | KEYCNT_CONDITION_AND | KEY_A | KEY_START,
        );
        sys.set_controller(KEY_A);
        assert_eq!(sys.cpu.memory.if_flags, 0);
        sys.set_controller(KEY_A | KEY_START);
        assert_eq!(sys.cpu.memory.if_flags, IRQ_KEYPAD);
    }

    #[test]
    fn reset_is_the_same_as_power_on() {
        // Counts in work RAM, with the display and a timer on
        let mut rom = Vec::new();
        for word in [
            0xE3A0_1404u32, // MOV R1, #0x04000000
            0xE3A0_2B01,    // MOV R2, #0x400
            0xE1C1_20B0,    // STRH R2, [R1]
            0xE3A0_3080,    // MOV R3, #0x80
            0xE281_1C01,    // ADD R1, R1, #0x100
            0xE1C1_30B2,    // STRH R3, [R1, #2]
            0xE3A0_4402,    // MOV R4, #0x02000000
            0xE594_5000,    // loop: LDR R5, [R4]
            0xE285_5001,    // ADD R5, R5, #1
            0xE584_5000,    // STR R5, [R4]
            0xEAFF_FFFB,    // B loop
        ] {
            rom.extend(word.to_le_bytes());
        }
        rom.resize(0x200, 0);
        let machine = || {
            let mut sys = GbaSystem::new();
            sys.mount("Cartridge", &rom).unwrap();
            sys
        };
        let mut used = machine();
        used.cpu.memory.write_byte(SAVE_MEMORY, 0x42);
        for _ in 0..3 {
            used.step_frame().unwrap();
        }
        used.reset();
        assert_eq!(used.cpu.memory.read_byte(SAVE_MEMORY), 0x42);

        let mut new = machine();
        new.cpu.memory.write_byte(SAVE_MEMORY, 0x42);
        for sys in [&mut used, &mut new] {
            sys.step_frame().unwrap();
            assert_ne!(sys.cpu.memory.read_word(0x0200_0000), 0);
        }
        assert_eq!(used.save_state(), new.save_state());
    }

    #[test]
    fn save_memory_has_a_bus_of_one_byte() {
        let mut bus = GbaBus::new();
        assert_eq!(bus.read_halfword(SAVE_MEMORY), 0xFFFF);
        bus.write_word(SAVE_MEMORY + 1, 0x1122_3344);
        assert_eq!(bus.read_word(SAVE_MEMORY), 0xFFFF_FFFF);
        assert_eq!(bus.read_word(SAVE_MEMORY + 1), 0x3333_3333);
        // Mirrored every 32 KB, up to the end of the region
        assert_eq!(bus.read_byte(0x0FFF_8001), 0x33);
    }

    #[test]
    fn stop_halts_until_keypad_irq() {
        let mut sys = GbaSystem::new();
        // B . in ROM
        sys.cpu.memory.load_rom(&0xEAFF_FFFEu32.to_le_bytes());
        sys.cpu.gpr[15] = 0x0800_0000;
        sys.cpu.memory.ie = IRQ_KEYPAD;
        sys.cpu
            .memory
            .write_halfword(0x0400_0132, KEYCNT_IRQ_ENABLE | KEY_A);
        sys.cpu.memory.write_byte(0x0400_0301, 0x80);

        sys.step_frame().unwrap();
        assert!(sys.cpu.halted);
        sys.set_controller(KEY_A);
        sys.step_frame().unwrap();
        assert!(!sys.cpu.halted);
    }

    #[test]
    fn vblank_flag_covers_lines_160_to_226() {
        let mut sys = GbaSystem::new();
        for (line, expected) in [(159, 0), (160, 1), (226, 1), (227, 0)] {
            sys.scanline = line;
            sys.update_display_status();
            let flag = sys.cpu.memory.io[REG_DISPSTAT] & DISPSTAT_VBLANK;
            assert_eq!(flag, expected, "line {line}");
        }
    }

    #[test]
    fn fifo_refill_only_runs_the_matching_dma() {
        let mut sys = GbaSystem::new();
        let bus = &mut sys.cpu.memory;
        // DMA1 -> FIFO A, DMA2 -> FIFO B, both special timing with repeat
        for (base, fifo) in [(0x0400_00BCu32, 0x0400_00A0), (0x0400_00C8, 0x0400_00A4)] {
            bus.write_word(base, 0x0200_0000);
            bus.write_word(base + 4, fifo);
            bus.write_halfword(base + 10, 0xB600);
        }
        bus.dma.request_fifo_refill(0b10); // FIFO B only

        // Two cycles, and 4 words from the external work RAM at 6 + 1 cycles
        assert_eq!(sys.execute_dma(), 30);
        sys.cpu.memory.dma.request_fifo_refill(0b11);
        assert_eq!(sys.execute_dma(), 60);
    }

    #[test]
    fn the_sound_timer_goes_on_while_dma_stops_the_cpu() {
        let mut sys = GbaSystem::new();
        let mut rom = vec![0u8; 0x400];
        rom[..4].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes()); // b .
        sys.mount("Cartridge", &rom).unwrap();
        let bus = &mut sys.cpu.memory;
        // Timer 0 asks for a sample every 1254 cycles, which is 224 in a frame.
        // DMA1 brings them to FIFO A.
        bus.write_halfword(0x0400_0084, 0x80);
        bus.write_halfword(0x0400_0082, 0x0B04);
        bus.write_word(0x0400_00BC, 0x0200_0000);
        bus.write_word(0x0400_00C0, 0x0400_00A0);
        bus.write_halfword(0x0400_00C6, 0xB600);
        bus.write_halfword(0x0400_0100, 0u16.wrapping_sub(1254));
        bus.write_halfword(0x0400_0102, 0x80);
        // DMA0 copies at every HBlank, and DMA3 a lot at every VBlank
        for (base, words, control) in [(0x0400_00B0u32, 32, 0xA640u16), (0x0400_00D4, 8192, 0x9640)]
        {
            bus.write_word(base, 0x0202_0000);
            bus.write_word(base + 4, 0x0300_0000);
            bus.write_halfword(base + 8, words);
            bus.write_halfword(base + 10, control);
        }

        for _ in 0..7 {
            sys.step_frame().unwrap();
        }
        // The samples of seven frames, and at most what the FIFO holds
        let read = sys.cpu.memory.dma.channel(1).unwrap().src_addr - 0x0200_0000;
        assert!((1568..=1568 + 32).contains(&read), "{read}");
    }
}

//! PIF (Peripheral Interface) - Controller and boot ROM interface
//!
//! The PIF chip handles:
//! - Boot ROM execution (IPL3 bootstrap)
//! - Controller communication (N64 controllers, memory cards, etc.)
//! - EEPROM save data access
//! - RTC (Real-Time Clock) for some games
//!
//! # Controller Interface
//!
//! N64 controllers communicate via the PIF using a command/response protocol:
//! - **Command 0x00**: Controller info/status
//! - **Command 0x01**: Read controller state (buttons, stick)
//! - **Command 0x02**: Read controller pak (memory card)
//! - **Command 0x03**: Write controller pak
//!
//! Controller state is accessed via PIF RAM at address 0x1FC007C0-0x1FC007FF
//! Games write command blocks to PIF RAM, then read response blocks.
//!
//! ## Button State Convention
//!
//! **IMPORTANT**: N64 controllers use **active-high logic** for button states:
//! - **1 = Button pressed** (bit set)
//! - **0 = Button released** (bit clear)
//!
//! This is different from some other systems:
//! - Game Boy uses active-low (0 = pressed, 1 = released)
//! - NES uses active-high (1 = pressed, 0 = released)
//!
//! Button layout in 16-bit response:
//! - Bits 15-12: A, B, Z, Start
//! - Bits 11-8: D-Up, D-Down, D-Left, D-Right
//! - Bits 7-6: Reserved
//! - Bits 5-4: L, R
//! - Bits 3-0: C-Up, C-Down, C-Left, C-Right
//!
//! Analog stick uses signed 8-bit range:
//! - X axis: -128 (left) to +127 (right)
//! - Y axis: -128 (down) to +127 (up)
//!
//! # EEPROM Interface
//!
//! N64 games use EEPROM for save data storage. Two sizes are supported:
//! - **4Kbit EEPROM**: 512 bytes (64 blocks of 8 bytes)
//! - **16Kbit EEPROM**: 2048 bytes (256 blocks of 8 bytes)
//!
//! EEPROM commands via PIF RAM:
//! - **Command 0x04**: Read EEPROM block (8 bytes)
//!   - Format: [T=2, R=8, cmd=0x04, block]
//!   - Returns 8 bytes from specified block
//! - **Command 0x05**: Write EEPROM block (8 bytes)
//!   - Format: [T=10, R=1, cmd=0x05, block, data[8]]
//!   - Returns status byte (0x00 = success, 0x80 = error)
//!
//! # Implementation
//!
//! This is a simplified PIF implementation:
//! - Basic controller communication (buttons and analog stick)
//! - EEPROM support with persistence
//! - Controller accessory slot (Controller Pak) via [`crate::accessory`]
//! - Minimal boot ROM (just enough to start games)

/// N64 controller button flags
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ControllerButtons {
    /// A button
    pub a: bool,
    /// B button
    pub b: bool,
    /// Z trigger
    pub z: bool,
    /// Start button
    pub start: bool,
    /// D-pad Up
    pub d_up: bool,
    /// D-pad Down
    pub d_down: bool,
    /// D-pad Left
    pub d_left: bool,
    /// D-pad Right
    pub d_right: bool,
    /// L trigger
    pub l: bool,
    /// R trigger
    pub r: bool,
    /// C-Up button
    pub c_up: bool,
    /// C-Down button
    pub c_down: bool,
    /// C-Left button
    pub c_left: bool,
    /// C-Right button
    pub c_right: bool,
}

impl ControllerButtons {
    /// Pack buttons into 16-bit value for controller state response
    /// Bit layout (from MSB to LSB):
    /// 15: A, 14: B, 13: Z, 12: Start
    /// 11: D-Up, 10: D-Down, 9: D-Left, 8: D-Right
    /// 7: ?, 6: ?, 5: L, 4: R
    /// 3: C-Up, 2: C-Down, 1: C-Left, 0: C-Right
    pub fn to_u16(&self) -> u16 {
        let mut value = 0u16;

        if self.a {
            value |= 1 << 15;
        }
        if self.b {
            value |= 1 << 14;
        }
        if self.z {
            value |= 1 << 13;
        }
        if self.start {
            value |= 1 << 12;
        }
        if self.d_up {
            value |= 1 << 11;
        }
        if self.d_down {
            value |= 1 << 10;
        }
        if self.d_left {
            value |= 1 << 9;
        }
        if self.d_right {
            value |= 1 << 8;
        }
        if self.l {
            value |= 1 << 5;
        }
        if self.r {
            value |= 1 << 4;
        }
        if self.c_up {
            value |= 1 << 3;
        }
        if self.c_down {
            value |= 1 << 2;
        }
        if self.c_left {
            value |= 1 << 1;
        }
        if self.c_right {
            value |= 1 << 0;
        }

        value
    }
}

/// Controller state (buttons + analog stick)
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct ControllerState {
    /// Button states
    pub buttons: ControllerButtons,
    /// Analog stick X (-128 to 127, left to right)
    pub stick_x: i8,
    /// Analog stick Y (-128 to 127, down to up)
    pub stick_y: i8,
}

/// EEPROM type and size
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EepromType {
    /// No EEPROM present
    None,
    /// 4Kbit EEPROM (512 bytes, 64 blocks of 8 bytes)
    Eeprom4K,
    /// 16Kbit EEPROM (2048 bytes, 256 blocks of 8 bytes)
    Eeprom16K,
}

use serde::{Deserialize, Serialize};
impl EepromType {
    /// Capacity in bytes.
    fn size(self) -> usize {
        match self {
            EepromType::None => 0,
            EepromType::Eeprom4K => 512,
            EepromType::Eeprom16K => 2048,
        }
    }
}

use emu_core::rtc_joybus::{self, JoybusRtc};

use crate::accessory::{
    address_crc, data_crc, Accessory, AccessoryKind, ControllerPak, RumblePak, CONTROLLER_PAK_SIZE,
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Pif {
    /// PIF RAM (2KB)
    #[serde(with = "emu_core::serde_state::big_array")]
    ram: [u8; 0x800],

    /// Controller 1 state
    controller1: ControllerState,

    /// Controller 2 state
    controller2: ControllerState,

    /// Controller 3 state
    controller3: ControllerState,

    /// Controller 4 state
    controller4: ControllerState,

    /// EEPROM type
    eeprom_type: EepromType,

    /// EEPROM data storage (max 2KB for 16Kbit)
    #[serde(with = "emu_core::serde_state::blob")]
    eeprom_data: Vec<u8>,

    /// The game changed the EEPROM since it was last saved.
    eeprom_dirty: bool,

    /// It is not known which EEPROM the cartridge has: answer as the small
    /// one until the game uses a block that only the large one has.
    eeprom_grows: bool,

    /// Clock of the cartridge. Not in states of version 0.0.47 and older.
    #[serde(default)]
    rtc: Option<JoybusRtc>,

    /// Accessory plugged into each controller's expansion slot (index 0 =
    /// controller 1). Each has a Controller Pak by default.
    paks: [Option<Accessory>; 4],

    /// Rumble Paks, each in place of what is in `paks`. That stays there, so
    /// that a Controller Pak keeps its saves.
    /// Not in states of version 0.0.47 and older.
    #[serde(default)]
    rumble_paks: [Option<Accessory>; 4],

    /// Set when an accessory was inserted or removed; the next controller
    /// status reports "pak changed" (0x03) and pak transfers fail until then.
    pak_detect_latched: [bool; 4],

    /// Whether a controller is plugged into each of the 4 ports. An empty
    /// port does not answer joybus commands (the PIF flags "no device").
    controller_connected: [bool; 4],

    /// Joybus channel latches set when the command list is parsed (SI write
    /// with command bit 0): PIF RAM offset (0..64) of each channel's command,
    /// or `None` when the channel is skipped. Channels 0-3 are the
    /// controller ports, 4 is the cartridge (EEPROM).
    joy_address: [Option<usize>; 5],

    /// Channel reset requested (`0xFD`) in the parsed command list.
    joy_reset: [bool; 5],
}

/// Replace the challenge (30 values of 4 bits) with the answer of a CIC-6105.
///
/// Each answer depends on the challenge value and a key. The next key comes
/// from the answer through one of two tables; the answer and the table in use
/// also decide which table is next. Games with this chip stop working when
/// the answer is wrong.
fn cic_6105_response(data: &mut [u8]) {
    const KEYS: [[u8; 16]; 2] = [
        [4, 7, 10, 7, 14, 5, 14, 1, 12, 15, 8, 15, 6, 3, 6, 9],
        [4, 1, 10, 7, 14, 5, 14, 1, 12, 9, 8, 5, 6, 3, 12, 9],
    ];
    let mut key = 11u8;
    let mut table = 0;
    for value in data {
        let answer = (key + 5 * *value) & 0xF;
        *value = answer;
        key = KEYS[table][answer as usize];
        let sign = answer >> 3;
        let magnitude = if sign == 1 { !answer } else { answer } & 7;
        table = match (table, answer) {
            (1, 1 | 9) => 1,
            (1, 11 | 14) => 0,
            _ if magnitude % 3 == 1 => sign as usize,
            _ => 1 - sign as usize,
        };
    }
}

impl Pif {
    /// Create new PIF with default state
    pub fn new() -> Self {
        Self {
            ram: [0; 0x800],
            controller1: ControllerState::default(),
            controller2: ControllerState::default(),
            controller3: ControllerState::default(),
            controller4: ControllerState::default(),
            eeprom_type: EepromType::None,
            eeprom_data: Vec::new(),
            eeprom_dirty: false,
            eeprom_grows: false,
            rtc: None,
            paks: std::array::from_fn(|_| {
                Some(Accessory::ControllerPak(ControllerPak::formatted()))
            }),
            rumble_paks: Default::default(),
            pak_detect_latched: [true; 4],
            controller_connected: [true, false, false, false],
            joy_address: [None; 5],
            joy_reset: [false; 5],
        }
    }

    /// The state after the power is switched on. Everything that is plugged in
    /// stays, and so does the EEPROM.
    pub fn power_on(&mut self) {
        self.ram.fill(0);
        self.init_rom();
        for pak in self.rumble_paks.iter_mut().flatten() {
            *pak = Accessory::RumblePak(RumblePak::default());
        }
        self.pak_detect_latched = std::array::from_fn(|i| self.pak(i).is_some());
        self.joy_address = [None; 5];
        self.joy_reset = [false; 5];
    }

    /// Plug a controller into (or remove it from) port `channel` (0-3).
    pub fn set_controller_connected(&mut self, channel: usize, connected: bool) {
        if channel < 4 {
            self.controller_connected[channel] = connected;
        }
    }

    /// Whether a controller is plugged into port `channel` (0-3).
    #[cfg(test)]
    pub fn controller_connected(&self, channel: usize) -> bool {
        channel < 4 && self.controller_connected[channel]
    }

    /// Fit a blank EEPROM (or none) to the cartridge. With `grows` the 4 Kbit
    /// one becomes a 16 Kbit one when the game uses a block above 63.
    pub fn set_eeprom_type(&mut self, eeprom_type: EepromType, grows: bool) {
        self.eeprom_type = eeprom_type;
        self.eeprom_grows = grows;
        self.eeprom_dirty = false;
        self.eeprom_data = vec![0xFF; eeprom_type.size()];
    }

    /// Put a clock into the cartridge, or remove it.
    pub fn set_has_rtc(&mut self, has_rtc: bool) {
        self.rtc = has_rtc.then(JoybusRtc::new);
    }

    /// Fit an EEPROM holding `data` (512 or 2048 bytes) to the cartridge.
    pub fn load_eeprom(&mut self, data: Vec<u8>) -> Result<(), String> {
        let eeprom_type = [EepromType::Eeprom4K, EepromType::Eeprom16K]
            .into_iter()
            .find(|t| t.size() == data.len())
            .ok_or_else(|| format!("an EEPROM cannot hold {} bytes", data.len()))?;
        self.set_eeprom_type(eeprom_type, false);
        self.eeprom_data = data;
        Ok(())
    }

    /// Contents of the EEPROM, if there is one.
    pub fn eeprom(&self) -> Option<&[u8]> {
        (self.eeprom_type != EepromType::None).then_some(&self.eeprom_data[..])
    }

    /// The game changed the EEPROM since it was last saved.
    pub fn eeprom_dirty(&self) -> bool {
        self.eeprom_dirty
    }

    /// The contents were replaced and are not saved yet.
    pub fn mark_eeprom_changed(&mut self) {
        self.eeprom_dirty = true;
    }

    /// Continue from a saved state, with the controllers that are plugged in
    /// now. A Controller Pak that gets other contents counts as changed.
    pub fn load_state(&mut self, state: Pif) {
        let mut old = std::mem::replace(self, state);
        self.controller_connected = old.controller_connected;
        if self.rtc.is_none() {
            self.rtc = old.rtc.take();
        }
        for channel in 0..4 {
            self.set_accessory(channel, old.accessory(channel));
            match (
                self.controller_pak_mut(channel),
                old.controller_pak_mut(channel),
            ) {
                (Some(new), Some(old)) => new.replaces(old),
                (Some(new), None) => new.mark_changed(),
                // Controllers 2-4 had no pak in older states
                (None, Some(_)) => {
                    let pak = old.paks[channel].take();
                    self.set_pak(channel, pak);
                }
                (None, None) => {}
            }
        }
    }

    pub fn mark_eeprom_saved(&mut self) {
        self.eeprom_dirty = false;
    }

    /// Whether the parts of a loaded state fit together.
    pub fn is_consistent(&self) -> bool {
        self.eeprom_data.len() == self.eeprom_type.size()
            && (0..4).all(|i| {
                self.controller_pak(i)
                    .is_none_or(|p| p.image().len() == CONTROLLER_PAK_SIZE)
            })
            && self.joy_address.iter().flatten().all(|&a| a < 64)
    }

    /// Initialize PIF ROM in RAM
    pub fn init_rom(&mut self) {
        // PIF ROM starts at offset 0 in PIF RAM
        // The IPL3 bootloader will:
        // 1. Copy ROM header (0x1000 bytes) to RDRAM 0x00000000
        // 2. Initialize CP0 registers
        // 3. Copy ROM segments to RDRAM
        // 4. Jump to ROM entry point (usually 0x80000400)

        // For now, we implement a minimal boot sequence that jumps to cartridge code
        // Commercial ROMs will need full IPL3 emulation (implemented in bus.rs)

        let pif_rom: Vec<u32> = vec![
            // Jump to test ROM code at 0x10001000 (cartridge ROM + 0x1000)
            // Using cached address 0x90001000 (KSEG0 cached)
            0x3C089000, // lui $t0, 0x9000  # Upper 16 bits
            0x35081000, // ori $t0, $t0, 0x1000  # Lower 16 bits = 0x90001000
            0x01000008, // jr $t0  # Jump to $t0
            0x00000000, // nop (delay slot)
        ];

        // Write PIF ROM to PIF RAM
        for (i, &instr) in pif_rom.iter().enumerate() {
            let offset = i * 4;
            if offset + 3 < self.ram.len() {
                let bytes = instr.to_be_bytes();
                self.ram[offset] = bytes[0];
                self.ram[offset + 1] = bytes[1];
                self.ram[offset + 2] = bytes[2];
                self.ram[offset + 3] = bytes[3];
            }
        }
    }

    /// Identify the CIC lockout chip from the CRC-32 of the IPL3 boot code
    /// (ROM 0x40..0x1000). Returns the CIC model and its seed (IPL2 passes
    /// the seed to IPL3 in $s6 and PIF RAM).
    ///
    /// CRC values from n64brew "CIC-NUS" and the CIC tables used by ares and
    /// mupen64plus. Unknown IPL3s (e.g. libdragon's open-source IPL3) get
    /// the CIC-6102 seed.
    pub fn detect_cic(rom_data: &[u8]) -> (u16, u8) {
        if rom_data.len() < 0x1000 {
            return (6102, 0x3F);
        }
        match crc32(&rom_data[0x40..0x1000]) {
            0x6170_A4A1 => (6101, 0x3F),
            0x90BB_6CB5 => (6102, 0x3F),
            0x0B05_0EE0 => (6103, 0x78),
            0x98BC_2C86 => (6105, 0x91),
            0xACC8_580A => (6106, 0x85),
            0x009E_9EA3 => (7102, 0x3F),
            _ => (6102, 0x3F),
        }
    }

    /// Set up PIF RAM for IPL3 boot.
    /// Places the CIC seed in PIF RAM and sets the boot status byte
    /// to signal IPL3 to start.
    ///
    /// PIF RAM is 64 bytes at the end of the PIF address space:
    /// - Physical 0x1FC007C0-0x1FC007FF (offset 0x7C0-0x7FF in our array)
    /// - CIC seed at PIF RAM byte 0x24 (array offset 0x7E4)
    /// - Boot status at PIF RAM byte 0x3F (array offset 0x7FF)
    pub fn setup_boot(&mut self, cic_seed: u8) {
        // PIF RAM base offset in our 2KB array
        const PIF_RAM_BASE: usize = 0x7C0;

        // CIC seed at PIF RAM byte 0x24-0x27
        // IPL3 reads this to determine CIC variant for checksum calculation
        self.ram[PIF_RAM_BASE + 0x24] = 0x00;
        self.ram[PIF_RAM_BASE + 0x25] = 0x00;
        self.ram[PIF_RAM_BASE + 0x26] = (cic_seed >> 4) & 0x0F;
        self.ram[PIF_RAM_BASE + 0x27] = cic_seed & 0x0F;

        // Boot status byte: 0x08 signals that PIF boot is complete
        // and IPL3 should proceed with game boot
        self.ram[PIF_RAM_BASE + 0x3F] = 0x08;
    }

    /// Extract the entry point from the ROM header.
    /// Entry point is at offset 0x08 in the ROM header (4 bytes, big-endian).
    pub fn extract_entry_point(rom_data: &[u8]) -> u64 {
        if rom_data.len() >= 0x0C {
            u32::from_be_bytes([
                rom_data[0x08],
                rom_data[0x09],
                rom_data[0x0A],
                rom_data[0x0B],
            ]) as u64
        } else {
            0x80000400
        }
    }

    /// Perform IPL3 boot setup for commercial ROMs.
    /// Instead of HLE-copying ROM data to RDRAM, this sets up the state for
    /// Read from PIF RAM
    pub fn read_ram(&self, offset: u32) -> u8 {
        let addr = (offset & 0x7FF) as usize;
        self.ram[addr]
    }

    /// Write to PIF RAM
    pub fn write_ram(&mut self, offset: u32, value: u8) {
        let addr = (offset & 0x7FF) as usize;
        self.ram[addr] = value;
    }

    /// Parse the joybus command list in PIF RAM (0x7C0-0x7FF) and latch
    /// where each channel's command starts.
    ///
    /// Format (per channel, channels 0-3 = controller ports, 4 = cartridge):
    /// - `0x00`: skip this channel
    /// - `0xFD`: channel reset
    /// - `0xFE`: end of command list
    /// - `0xFF`: alignment padding (does not advance the channel)
    /// - otherwise `T R tx[T] rx[R]`: T/R low 6 bits are the byte counts.
    ///
    /// The real PIF parses the list when the CPU writes PIF RAM with command
    /// bit 0 set, and then *runs* the latched commands on every following
    /// 64-byte SI read (see [`Pif::joy_run`]). libultra relies on this: after
    /// one `osContStartReadData` setup it only issues SI reads to poll the
    /// controllers. Behaviour follows ares' PIF HLE (`joyParse`/`joyRun`).
    fn joy_parse(&mut self) {
        const BASE: usize = 0x7C0;
        self.joy_address = [None; 5];
        self.joy_reset = [false; 5];
        let mut off: usize = 0;
        let mut channel: usize = 0;

        while channel < 5 && off < 64 {
            let send = self.ram[BASE + off];
            off += 1;
            match send {
                0xFE => break,
                0xFF => continue,
                0x00 => {
                    channel += 1;
                    continue;
                }
                0xFD => {
                    self.joy_reset[channel] = true;
                    channel += 1;
                    continue;
                }
                _ => {}
            }
            let cmd_off = off - 1;
            if off >= 64 {
                break;
            }
            let recv = self.ram[BASE + off];
            off += 1;
            off += (send & 0x3F) as usize + (recv & 0x3F) as usize;
            if off > 64 {
                break;
            }
            self.joy_address[channel] = Some(cmd_off);
            channel += 1;
        }
    }

    /// Run the latched joybus commands and write the responses into PIF RAM.
    /// The PIF writes R back with bit 7 set when no device answered and bit 6
    /// on receive overrun.
    fn joy_run(&mut self) {
        const BASE: usize = 0x7C0;
        for ch in 0..5 {
            if self.joy_reset[ch] {
                continue;
            }
            let Some(cmd_off) = self.joy_address[ch] else {
                continue;
            };
            let send = self.ram[BASE + cmd_off];
            if send & 0xC0 != 0 {
                continue; // skip / reset flags on the length byte
            }
            let recv_pos = BASE + cmd_off + 1;
            let t = (send & 0x3F) as usize;
            let r = (self.ram[recv_pos] & 0x3F) as usize;
            if cmd_off + 2 + t + r > 64 {
                continue;
            }
            self.ram[recv_pos] = r as u8;
            let data_start = recv_pos + 1;
            let (valid, over) = if ch < 4 {
                if self.controller_connected[ch] {
                    self.controller_command(ch, t, r, data_start)
                } else {
                    (false, false)
                }
            } else {
                self.cartridge_command(t, r, data_start)
            };
            if !valid {
                self.ram[recv_pos] = 0x80 | r as u8;
            } else if over {
                self.ram[recv_pos] = 0x40 | r as u8;
            }
        }
    }

    /// Controller port command. Returns (valid, overrun).
    fn controller_command(
        &mut self,
        channel: usize,
        t: usize,
        r: usize,
        data_start: usize,
    ) -> (bool, bool) {
        if t == 0 {
            return (false, false);
        }
        let cmd = self.ram[data_start];
        let resp = data_start + t;
        match cmd {
            // Info / reset: device type 0x0500 (standard controller) + pak status
            0x00 | 0xFF if r >= 3 => {
                self.ram[resp] = 0x05;
                self.ram[resp + 1] = 0x00;
                self.ram[resp + 2] = match (self.pak(channel), self.pak_detect_latched[channel]) {
                    (Some(_), true) => 0x03,  // pak inserted since last status
                    (Some(_), false) => 0x01, // pak present
                    (None, _) => 0x02,        // no pak
                };
                self.pak_detect_latched[channel] = false;
                (true, false)
            }
            0x01 if r >= 4 => {
                let state = self.controller_by_index(channel);
                self.write_controller_state(resp, &state);
                (true, r > 4)
            }
            0x02 if t >= 3 && r >= 1 => {
                self.pak_read(channel, r, data_start, resp);
                (true, false)
            }
            0x03 if t >= 4 && r >= 1 => {
                self.pak_write(channel, t, data_start, resp);
                (true, false)
            }
            _ => {
                use emu_core::logging::{log, LogCategory, LogLevel};
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!(
                        "PIF: unhandled controller command 0x{:02X} ch={} T={} R={}",
                        cmd, channel, t, r
                    )
                });
                (false, false)
            }
        }
    }

    /// Cartridge (channel 4) joybus command: EEPROM and clock. Returns (valid, overrun).
    fn cartridge_command(&mut self, t: usize, r: usize, data_start: usize) -> (bool, bool) {
        if t == 0 {
            return (false, false);
        }
        let cmd = self.ram[data_start];
        let resp = data_start + t;
        if let (Some(rtc), 0x06..=0x08) = (&mut self.rtc, cmd) {
            let now = JoybusRtc::host_time();
            let block_start = data_start + 1;
            match cmd {
                0x06 if r >= 3 => {
                    self.ram[resp..resp + 2].copy_from_slice(&rtc_joybus::DEVICE);
                    self.ram[resp + 2] = rtc.status();
                }
                0x07 if t >= 2 && r >= 9 => {
                    let data = rtc.read(self.ram[block_start], now);
                    self.ram[resp..resp + 8].copy_from_slice(&data);
                    self.ram[resp + 8] = rtc.status();
                }
                0x08 if t >= 10 && r >= 1 => {
                    let data = std::array::from_fn(|i| self.ram[block_start + 1 + i]);
                    rtc.write(self.ram[block_start], data, now);
                    self.ram[resp] = rtc.status();
                }
                _ => return (false, false),
            }
            return (true, false);
        }
        if self.eeprom_type == EepromType::None {
            return (false, false);
        }
        match cmd {
            // Status: 4 Kbit = 0x0080, 16 Kbit = 0x00C0; third byte = busy
            0x00 | 0xFF if r >= 3 => {
                self.ram[resp] = 0x00;
                self.ram[resp + 1] = if self.eeprom_type == EepromType::Eeprom16K {
                    0xC0
                } else {
                    0x80
                };
                self.ram[resp + 2] = 0x00;
                (true, false)
            }
            0x04 if t >= 2 && r >= 8 => {
                let block = self.ram[data_start + 1];
                self.grow_eeprom(block);
                self.read_eeprom_block(resp, block);
                (true, false)
            }
            0x05 if t >= 10 && r >= 1 => {
                let block = self.ram[data_start + 1];
                self.grow_eeprom(block);
                let mut data = [0u8; 8];
                data.copy_from_slice(&self.ram[data_start + 2..data_start + 10]);
                self.write_eeprom_block(resp, block, &data);
                (true, false)
            }
            _ => (false, false),
        }
    }

    /// See [`Self::set_eeprom_type`].
    fn grow_eeprom(&mut self, block: u8) {
        if self.eeprom_grows && self.eeprom_type == EepromType::Eeprom4K && block >= 64 {
            self.eeprom_type = EepromType::Eeprom16K;
            self.eeprom_data.resize(EepromType::Eeprom16K.size(), 0xFF);
        }
    }

    /// Return the controller state for the given 0-based channel index.
    fn controller_by_index(&self, channel: usize) -> ControllerState {
        match channel {
            0 => self.controller1,
            1 => self.controller2,
            2 => self.controller3,
            3 => self.controller4,
            _ => ControllerState::default(),
        }
    }

    // -----------------------------------------------------------------------
    // Accessory slot (Controller Pak, ...) transfers
    // -----------------------------------------------------------------------

    /// Decode the aligned address of a pak command and check its CRC-5.
    /// Returns `None` when no accessory can answer (no pak, detect latched
    /// or bad address CRC).
    fn pak_address(&self, channel: usize, data_start: usize) -> (u16, bool) {
        let hi = self.ram[data_start + 1];
        let lo = self.ram[data_start + 2];
        let address = (u16::from(hi) << 8 | u16::from(lo)) & !0x1F;
        let ok = self.pak(channel).is_some()
            && !self.pak_detect_latched[channel]
            && address_crc(address) == lo & 0x1F;
        (address, ok)
    }

    /// Joybus 0x02: read 32 bytes from the accessory + data CRC.
    fn pak_read(&mut self, channel: usize, r: usize, data_start: usize, resp: usize) {
        let (address, ok) = self.pak_address(channel, data_start);
        let mut buf = [0u8; 32];
        let len = r.min(32);
        if ok {
            if let Some(pak) = self.pak_mut(channel) {
                pak.read(address, &mut buf[..len]);
            }
        }
        self.ram[resp..resp + len].copy_from_slice(&buf[..len]);
        if r >= 33 {
            let crc = data_crc(&buf);
            self.ram[resp + 32] = if ok { crc } else { crc ^ 0xFF };
        }
    }

    /// Joybus 0x03: write up to 32 bytes to the accessory, answer data CRC.
    fn pak_write(&mut self, channel: usize, t: usize, data_start: usize, resp: usize) {
        let (address, ok) = self.pak_address(channel, data_start);
        let len = (t - 3).min(32);
        let mut buf = [0u8; 32];
        buf[..len].copy_from_slice(&self.ram[data_start + 3..data_start + 3 + len]);
        if ok {
            if let Some(pak) = self.pak_mut(channel) {
                pak.write(address, &buf[..len]);
            }
        }
        let crc = if len == 32 { data_crc(&buf) } else { 0 };
        self.ram[resp] = if ok { crc } else { crc ^ 0xFF };
    }

    /// The accessory in a controller slot, if any.
    pub fn pak(&self, channel: usize) -> Option<&Accessory> {
        let rumble_pak = self.rumble_paks.get(channel)?.as_ref();
        rumble_pak.or(self.paks[channel].as_ref())
    }

    fn pak_mut(&mut self, channel: usize) -> Option<&mut Accessory> {
        let rumble_pak = self.rumble_paks.get_mut(channel)?.as_mut();
        rumble_pak.or(self.paks[channel].as_mut())
    }

    pub fn accessory(&self, channel: usize) -> AccessoryKind {
        match self.rumble_paks.get(channel) {
            Some(Some(_)) => AccessoryKind::RumblePak,
            _ => AccessoryKind::ControllerPak,
        }
    }

    /// Exchange the accessory while the machine runs. The game sees that.
    pub fn set_accessory(&mut self, channel: usize, kind: AccessoryKind) {
        if channel < 4 && self.accessory(channel) != kind {
            self.rumble_paks[channel] = match kind {
                AccessoryKind::ControllerPak => None,
                AccessoryKind::RumblePak => Some(Accessory::RumblePak(RumblePak::default())),
            };
            self.pak_detect_latched[channel] = true;
        }
    }

    /// The motor of a Rumble Pak is on.
    pub fn is_rumbling(&self, channel: usize) -> bool {
        matches!(self.pak(channel), Some(Accessory::RumblePak(pak)) if pak.is_on())
    }

    /// Insert (or with `None` remove) an accessory in a controller slot.
    pub fn set_pak(&mut self, channel: usize, pak: Option<Accessory>) {
        if channel < 4 {
            self.paks[channel] = pak;
            self.pak_detect_latched[channel] = true;
        }
    }

    /// Controller Pak in a slot, if that slot holds one.
    pub fn controller_pak(&self, channel: usize) -> Option<&ControllerPak> {
        match self.paks.get(channel) {
            Some(Some(Accessory::ControllerPak(p))) => Some(p),
            _ => None,
        }
    }

    /// Mutable Controller Pak in a slot, if that slot holds one.
    pub fn controller_pak_mut(&mut self, channel: usize) -> Option<&mut ControllerPak> {
        match self.paks.get_mut(channel) {
            Some(Some(Accessory::ControllerPak(p))) => Some(p),
            _ => None,
        }
    }

    /// Return the Controller Pak image of a slot (for persistence).
    pub fn save_mempak(&self, channel: usize) -> Option<Vec<u8>> {
        self.controller_pak(channel).map(|p| p.image().to_vec())
    }

    /// Insert a Controller Pak with a previously persisted image.
    pub fn load_mempak(&mut self, channel: usize, data: Vec<u8>) -> Result<(), String> {
        if channel >= 4 {
            return Err(format!("Invalid controller pak channel: {}", channel));
        }
        let pak = ControllerPak::from_image(&data)?;
        self.set_pak(channel, Some(Accessory::ControllerPak(pak)));
        Ok(())
    }

    /// Insert a freshly formatted Controller Pak, or remove the accessory.
    /// Enabling a slot that already holds a Controller Pak keeps its data.
    pub fn set_mempak_enabled(&mut self, channel: usize, enabled: bool) {
        if channel >= 4 {
            return;
        }
        if !enabled {
            self.set_pak(channel, None);
        } else if self.controller_pak(channel).is_none() {
            self.set_pak(
                channel,
                Some(Accessory::ControllerPak(ControllerPak::formatted())),
            );
        }
    }

    /// Read an 8-byte block from EEPROM
    fn read_eeprom_block(&mut self, offset: usize, block: u8) {
        use emu_core::logging::{log, LogCategory, LogLevel};

        if self.eeprom_type == EepromType::None {
            log(LogCategory::PPU, LogLevel::Warn, || {
                "PIF: EEPROM read attempted but no EEPROM configured".to_string()
            });
            // Return all zeros if no EEPROM
            for i in 0..8 {
                self.ram[offset + i] = 0x00;
            }
            return;
        }

        let block_size = 8;
        let max_blocks: u16 = match self.eeprom_type {
            EepromType::Eeprom4K => 64,   // 512 bytes / 8 = 64 blocks
            EepromType::Eeprom16K => 256, // 2048 bytes / 8 = 256 blocks
            EepromType::None => 0,
        };

        if (block as u16) >= max_blocks {
            log(LogCategory::PPU, LogLevel::Warn, || {
                format!(
                    "PIF: EEPROM read out of range: block {} (max {})",
                    block,
                    max_blocks - 1
                )
            });
            for i in 0..8 {
                self.ram[offset + i] = 0xFF;
            }
            return;
        }

        let addr = block as usize * block_size;
        log(LogCategory::PPU, LogLevel::Debug, || {
            format!("PIF: EEPROM read block {} at addr 0x{:03X}", block, addr)
        });

        // Copy 8 bytes from EEPROM to PIF RAM
        for i in 0..8 {
            self.ram[offset + i] = self.eeprom_data[addr + i];
        }
    }

    /// Write an 8-byte block to EEPROM
    fn write_eeprom_block(&mut self, offset: usize, block: u8, data: &[u8; 8]) {
        use emu_core::logging::{log, LogCategory, LogLevel};

        if self.eeprom_type == EepromType::None {
            log(LogCategory::PPU, LogLevel::Warn, || {
                "PIF: EEPROM write attempted but no EEPROM configured".to_string()
            });
            self.ram[offset] = 0x80; // Error status
            return;
        }

        let block_size = 8;
        let max_blocks: u16 = match self.eeprom_type {
            EepromType::Eeprom4K => 64,
            EepromType::Eeprom16K => 256,
            EepromType::None => 0,
        };

        if (block as u16) >= max_blocks {
            log(LogCategory::PPU, LogLevel::Warn, || {
                format!(
                    "PIF: EEPROM write out of range: block {} (max {})",
                    block,
                    max_blocks - 1
                )
            });
            self.ram[offset] = 0x80; // Error status
            return;
        }

        let addr = block as usize * block_size;
        log(LogCategory::PPU, LogLevel::Debug, || {
            format!("PIF: EEPROM write block {} at addr 0x{:03X}", block, addr)
        });

        let stored = &mut self.eeprom_data[addr..addr + 8];
        if stored != data {
            stored.copy_from_slice(data);
            self.eeprom_dirty = true;
        }

        self.ram[offset] = 0x00; // Success status
    }

    /// Write controller state to PIF RAM response block
    fn write_controller_state(&mut self, offset: usize, state: &ControllerState) {
        // Response format: [buttons_hi, buttons_lo, stick_x, stick_y]
        let buttons = state.buttons.to_u16();
        self.ram[offset] = (buttons >> 8) as u8; // High byte
        self.ram[offset + 1] = (buttons & 0xFF) as u8; // Low byte
        self.ram[offset + 2] = state.stick_x as u8;
        self.ram[offset + 3] = state.stick_y as u8;
    }

    /// Update controller 1 state
    pub fn set_controller1(&mut self, state: ControllerState) {
        self.controller1 = state;
    }

    /// Process PIF command block (called after SI DMA write completes)
    /// This is the main entry point for PIF command processing via SI DMA.
    pub fn process_commands(&mut self) {
        // Command byte bit 0: parse (latch) the joybus command list, then
        // clear the bit. The commands themselves run on the next SI read.
        if self.ram[0x7FF] & 0x01 != 0 {
            self.ram[0x7FF] &= !0x01;
            self.joy_parse();
        }
        // Bit 1: the CIC answers the challenge in bytes 0x30-0x3E.
        if self.ram[0x7FF] & 0x02 != 0 {
            self.ram[0x7FF] &= !0x02;
            const DATA: usize = 0x7F0;
            let mut nibbles: [u8; 30] =
                std::array::from_fn(|i| self.ram[DATA + i / 2] >> (4 * (1 - i % 2)) & 0xF);
            cic_6105_response(&mut nibbles);
            self.ram[DATA - 2..DATA].fill(0);
            for (i, n) in nibbles.as_chunks::<2>().0.iter().enumerate() {
                self.ram[DATA + i] = n[0] << 4 | n[1];
            }
        }
    }

    /// Called before a 64-byte SI read of PIF RAM (SI_PIF_ADDR_RD64B):
    /// runs the latched joybus commands so the read returns fresh
    /// controller/EEPROM responses.
    pub fn dma_read(&mut self) {
        self.joy_run();
    }

    /// Update controller 2 state
    pub fn set_controller2(&mut self, state: ControllerState) {
        self.controller2 = state;
    }

    /// Update controller 3 state
    pub fn set_controller3(&mut self, state: ControllerState) {
        self.controller3 = state;
    }

    /// Update controller 4 state
    pub fn set_controller4(&mut self, state: ControllerState) {
        self.controller4 = state;
    }

    /// Get controller 1 state (for testing/debugging)
    #[allow(dead_code)]
    pub fn controller1(&self) -> &ControllerState {
        &self.controller1
    }
}

impl Default for Pif {
    fn default() -> Self {
        Self::new()
    }
}

/// CRC-32 (IEEE 802.3, reflected, as used by zlib).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessory::CONTROLLER_PAK_SIZE;

    /// Run the joybus command list as an SI write DMA would (command bit 0).
    fn exec(pif: &mut Pif) {
        pif.ram[0x7FF] |= 1;
        pif.process_commands();
        pif.dma_read();
    }

    #[test]
    fn test_pif_creation() {
        let pif = Pif::new();
        assert!(!pif.controller1.buttons.a);
        assert_eq!(pif.controller1.stick_x, 0);
    }

    #[test]
    fn test_controller_buttons_packing() {
        let mut buttons = ControllerButtons::default();
        assert_eq!(buttons.to_u16(), 0);

        buttons.a = true;
        assert_eq!(buttons.to_u16(), 1 << 15);

        buttons.start = true;
        assert_eq!(buttons.to_u16(), (1 << 15) | (1 << 12));

        buttons.c_right = true;
        assert_eq!(buttons.to_u16(), (1 << 15) | (1 << 12) | 1);
    }

    #[test]
    fn test_ram_access() {
        let mut pif = Pif::new();

        pif.write_ram(0x100, 0x42);
        assert_eq!(pif.read_ram(0x100), 0x42);

        // Test wrapping
        pif.write_ram(0x900, 0x55); // Should wrap to 0x100
        assert_eq!(pif.read_ram(0x100), 0x55);
    }

    #[test]
    fn test_controller_state_write() {
        let mut pif = Pif::new();

        // Set controller state
        let mut state = ControllerState::default();
        state.buttons.a = true;
        state.buttons.start = true;
        state.stick_x = 64;
        state.stick_y = -32;
        pif.set_controller1(state);

        // Simulate game writing controller read command
        pif.write_ram(0x7C0, 0x01); // T=1 byte
        pif.write_ram(0x7C1, 0x04); // R=4 bytes
        pif.write_ram(0x7C2, 0x01); // Command 0x01 (read controller)

        exec(&mut pif);
        // Response should be written at 0x7C3
        let buttons_hi = pif.read_ram(0x7C3);
        let buttons_lo = pif.read_ram(0x7C4);
        let stick_x = pif.read_ram(0x7C5) as i8;
        let stick_y = pif.read_ram(0x7C6) as i8;

        // Check button bits
        assert_eq!(buttons_hi, 0x90); // Bits 15 (A) and 12 (Start) set
        assert_eq!(buttons_lo, 0x00);
        assert_eq!(stick_x, 64);
        assert_eq!(stick_y, -32);
    }

    #[test]
    fn test_init_rom() {
        let mut pif = Pif::new();
        pif.init_rom();

        // Check that PIF ROM was written
        assert_ne!(pif.read_ram(0), 0);

        // Check first instruction (lui $t0, 0x9000)
        let instr = u32::from_be_bytes([
            pif.read_ram(0),
            pif.read_ram(1),
            pif.read_ram(2),
            pif.read_ram(3),
        ]);
        assert_eq!(instr, 0x3C089000);
    }

    #[test]
    fn test_latched_commands_rerun_on_every_read() {
        // libultra sets up the read-controller list once (SI write with the
        // command bit) and then only issues SI reads; each read must return
        // the current controller state.
        let mut pif = Pif::new();
        pif.write_ram(0x7C0, 0x01);
        pif.write_ram(0x7C1, 0x04);
        pif.write_ram(0x7C2, 0x01);
        pif.write_ram(0x7C7, 0xFE);
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C3), 0x00);

        let mut st = ControllerState::default();
        st.buttons.start = true;
        st.stick_x = -40;
        pif.set_controller1(st);
        pif.dma_read();
        assert_eq!(pif.read_ram(0x7C3), 0x10); // Start = bit 12
        assert_eq!(pif.read_ram(0x7C5) as i8, -40);

        pif.set_controller1(ControllerState::default());
        pif.dma_read();
        assert_eq!(pif.read_ram(0x7C3), 0x00);
        assert_eq!(pif.read_ram(0x7C5), 0x00);
    }

    #[test]
    fn test_empty_port_reports_no_device() {
        let mut pif = Pif::new();
        // ch0 skipped, ch1 info command
        pif.write_ram(0x7C0, 0x00);
        pif.write_ram(0x7C1, 0x01);
        pif.write_ram(0x7C2, 0x03);
        pif.write_ram(0x7C3, 0x00);
        pif.write_ram(0x7C7, 0xFE);
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C2), 0x83); // no device on port 2

        pif.set_controller_connected(1, true);
        assert!(pif.controller_connected(1));
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C2), 0x03);
        assert_eq!(pif.read_ram(0x7C4), 0x05); // standard controller
    }

    #[test]
    fn test_multiple_controllers() {
        let mut pif = Pif::new();

        // Set controller 1
        let mut state1 = ControllerState::default();
        state1.buttons.a = true;
        pif.set_controller1(state1);

        // Set controller 2
        let mut state2 = ControllerState::default();
        state2.buttons.b = true;
        pif.set_controller2(state2);
        pif.set_controller_connected(1, true);

        // Write a proper two-channel PIF command block:
        //   Channel 0: [T=1, R=4, cmd=0x01, resp[4]] — controller 1 read (7 bytes)
        //   Channel 1: [T=1, R=4, cmd=0x01, resp[4]] — controller 2 read (starts at 0x7C7)
        pif.write_ram(0x7C0, 0x01); // ch0: T=1
        pif.write_ram(0x7C1, 0x04); // ch0: R=4
        pif.write_ram(0x7C2, 0x01); // ch0: cmd (read controller)
                                    // 0x7C3..0x7C6 = response bytes (written by PIF)
        pif.write_ram(0x7C7, 0x01); // ch1: T=1 (immediately follows ch0 response)
        pif.write_ram(0x7C8, 0x04); // ch1: R=4
        pif.write_ram(0x7C9, 0x01); // ch1: cmd (triggers re-parse)

        exec(&mut pif);
        // Controller 1 response is at 0x7C3
        let buttons1 = u16::from_be_bytes([pif.read_ram(0x7C3), pif.read_ram(0x7C4)]);
        assert_eq!(buttons1 & (1 << 15), 1 << 15); // A button

        // Controller 2 response is at 0x7CA (= 0x7C7 + 2 + 1)
        let buttons2 = u16::from_be_bytes([pif.read_ram(0x7CA), pif.read_ram(0x7CB)]);
        assert_eq!(buttons2 & (1 << 14), 1 << 14); // B button
    }

    #[test]
    fn test_button_state_active_high() {
        // Verify that N64 uses active-high logic (1 = pressed)
        let mut buttons = ControllerButtons::default();

        // No buttons pressed = all zeros
        assert_eq!(buttons.to_u16(), 0x0000);

        // Press A button (bit 15)
        buttons.a = true;
        assert_eq!(buttons.to_u16(), 0x8000);

        // Press multiple buttons
        buttons.b = true; // bit 14
        buttons.start = true; // bit 12
        buttons.d_up = true; // bit 11
        assert_eq!(buttons.to_u16(), 0xD800); // 1101 1000 0000 0000

        // Press all D-pad buttons
        buttons.d_down = true; // bit 10
        buttons.d_left = true; // bit 9
        buttons.d_right = true; // bit 8
        assert_eq!(buttons.to_u16() & 0x0F00, 0x0F00);

        // Press L and R triggers
        buttons.l = true; // bit 5
        buttons.r = true; // bit 4
        assert_eq!(buttons.to_u16() & 0x0030, 0x0030);

        // Press all C buttons
        buttons.c_up = true; // bit 3
        buttons.c_down = true; // bit 2
        buttons.c_left = true; // bit 1
        buttons.c_right = true; // bit 0
        assert_eq!(buttons.to_u16() & 0x000F, 0x000F);
    }

    #[test]
    fn test_analog_stick_range() {
        // Verify analog stick uses signed 8-bit range
        let mut state = ControllerState::default();

        // Center position
        assert_eq!(state.stick_x, 0);
        assert_eq!(state.stick_y, 0);

        // Full right/up
        state.stick_x = 127;
        state.stick_y = 127;
        assert_eq!(state.stick_x, 127);
        assert_eq!(state.stick_y, 127);

        // Full left/down
        state.stick_x = -128;
        state.stick_y = -128;
        assert_eq!(state.stick_x, -128);
        assert_eq!(state.stick_y, -128);
    }

    #[test]
    fn test_eeprom_4k_initialization() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, false);

        // Verify EEPROM storage is initialized to 0xFF (blank EEPROM default)
        let data = pif.eeprom().unwrap().to_vec();
        assert_eq!(data.len(), 512); // 4Kbit = 512 bytes
        assert!(data.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn test_eeprom_16k_initialization() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom16K, false);

        // Verify EEPROM storage is initialized to 0xFF
        let data = pif.eeprom().unwrap().to_vec();
        assert_eq!(data.len(), 2048); // 16Kbit = 2048 bytes
        assert!(data.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn test_eeprom_read_command() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, false);

        // Write some test data to EEPROM block 5
        let test_data = [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0];
        pif.write_ram(0x7C4, 0x0A); // T=10
        pif.write_ram(0x7C5, 0x01); // R=1
        pif.write_ram(0x7C6, 0x05); // cmd=0x05 (write)
        pif.write_ram(0x7C7, 5); // block=5
        for (i, &byte) in test_data.iter().enumerate() {
            pif.write_ram(0x7C8 + i as u32, byte);
        }

        exec(&mut pif);
        // Issue EEPROM read command for block 5
        pif.write_ram(0x7C4, 0x02); // T=2
        pif.write_ram(0x7C5, 0x08); // R=8
        pif.write_ram(0x7C6, 0x04); // cmd=0x04 (read)
        pif.write_ram(0x7C7, 5); // block=5

        exec(&mut pif);
        // Verify the data was read back correctly (response at 0x7C8)
        for (i, &expected) in test_data.iter().enumerate() {
            assert_eq!(pif.read_ram(0x7C8 + i as u32), expected);
        }
    }

    #[test]
    fn test_eeprom_write_command() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, false);

        // Write data to block 10
        let test_data = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x11];
        pif.write_ram(0x7C4, 0x0A); // T=10
        pif.write_ram(0x7C5, 0x01); // R=1
        pif.write_ram(0x7C6, 0x05); // cmd=0x05 (write)
        pif.write_ram(0x7C7, 10); // block=10
        for (i, &byte) in test_data.iter().enumerate() {
            pif.write_ram(0x7C8 + i as u32, byte);
        }

        exec(&mut pif);
        // Status byte should be 0x00 (success) at response offset 0x7D0
        assert_eq!(pif.read_ram(0x7D0), 0x00);

        exec(&mut pif);
        // Verify data was written to EEPROM by reading it back
        let saved_data = pif.eeprom().unwrap().to_vec();
        let block_offset = 10 * 8;
        assert_eq!(&saved_data[block_offset..block_offset + 8], &test_data);
    }

    #[test]
    fn test_eeprom_out_of_range_read() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, false);

        // Try to read block 64 (out of range for 4Kbit EEPROM, max is 63)
        pif.write_ram(0x7C4, 0x02); // T=2
        pif.write_ram(0x7C5, 0x08); // R=8
        pif.write_ram(0x7C6, 0x04); // cmd=0x04 (read)
        pif.write_ram(0x7C7, 64); // block=64 (invalid)

        exec(&mut pif);
        // Should return 0xFF for all bytes (error indication)
        for i in 0..8 {
            assert_eq!(pif.read_ram(0x7C8 + i as u32), 0xFF);
        }
    }

    #[test]
    fn test_eeprom_out_of_range_write() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, false);

        // Try to write to block 64 (out of range)
        pif.write_ram(0x7C4, 0x0A); // T=10
        pif.write_ram(0x7C5, 0x01); // R=1
        pif.write_ram(0x7C6, 0x05); // cmd=0x05 (write)
        pif.write_ram(0x7C7, 64); // block=64 (invalid)
        for i in 0..8 {
            pif.write_ram(0x7C8 + i as u32, i as u8);
        }

        exec(&mut pif);
        // Status byte should be 0x80 (error) at response offset 0x7D0
        assert_eq!(pif.read_ram(0x7D0), 0x80);
    }

    /// libultra's EEPROM probe: channels 0-3 skipped, 0xFF padding, status
    /// command on channel 4 (Donkey Kong 64 loops on this until answered).
    #[test]
    fn test_eeprom_status_on_cartridge_channel() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom16K, false);
        let block = [0, 0, 0, 0, 0xFF, 0x01, 0x03, 0x00, 0xFF, 0xFF, 0xFF, 0xFE];
        for (i, &b) in block.iter().enumerate() {
            pif.write_ram(0x7C0 + i as u32, b);
        }
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C6), 0x03, "R byte without error flag");
        assert_eq!(pif.read_ram(0x7C8), 0x00);
        assert_eq!(pif.read_ram(0x7C9), 0xC0, "16 Kbit EEPROM");
        assert_eq!(pif.read_ram(0x7CA), 0x00, "not busy");
        assert_eq!(pif.read_ram(0x7FF) & 1, 0, "command bit cleared");

        // No EEPROM: the PIF flags the channel as not present.
        let mut pif = Pif::new();
        for (i, &b) in block.iter().enumerate() {
            pif.write_ram(0x7C0 + i as u32, b);
        }
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C6), 0x83);
    }

    #[test]
    fn test_cartridge_clock() {
        let mut pif = Pif::new();
        let send = |pif: &mut Pif, bytes: &[u8]| {
            // Skip the four controllers
            let list = [&[0; 4], bytes, &[0xFE]].concat();
            for (i, &byte) in list.iter().enumerate() {
                pif.write_ram(0x7C0 + i as u32, byte);
            }
            exec(pif);
        };
        let status = [1, 3, 0x06, 0xFF, 0xFF, 0xFF];
        send(&mut pif, &status);
        assert_eq!(pif.read_ram(0x7C5), 0x83, "no clock");

        pif.set_has_rtc(true);
        send(&mut pif, &status);
        assert_eq!(
            [5, 7, 8, 9].map(|i| pif.read_ram(0x7C0 + i)),
            [3, 0, 0x10, 0]
        );
        // Stop it, set a time and read that back.
        send(&mut pif, &[10, 1, 0x08, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0xFF]);
        assert_eq!(pif.read_ram(0x7D0), 0x80);
        let time = [0x12, 0x34, 0x85, 0x24, 1, 0x12, 0x01, 0x01];
        send(&mut pif, &[&[10, 1, 0x08, 2][..], &time, &[0xFF]].concat());
        send(&mut pif, &[&[2, 9, 0x07, 2][..], &[0xFF; 9]].concat());
        let answer: Vec<u8> = (8..16).map(|i| pif.read_ram(0x7C0 + i)).collect();
        assert_eq!(answer, time);
    }

    #[test]
    fn test_eeprom_load_save() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, false);

        // Create test data
        let test_eeprom: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();

        // Load EEPROM data
        pif.load_eeprom(test_eeprom.clone()).unwrap();

        // Save and verify it matches
        let saved = pif.eeprom().unwrap().to_vec();
        assert_eq!(saved, test_eeprom);
    }

    #[test]
    fn test_eeprom_size_mismatch() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, false);

        assert!(pif.load_eeprom(vec![0u8; 1000]).is_err());
        assert_eq!(pif.eeprom().unwrap().len(), 512);
        // The data of a larger chip brings that chip
        pif.load_eeprom(vec![0u8; 2048]).unwrap();
        assert_eq!(pif.eeprom_type, EepromType::Eeprom16K);
    }

    #[test]
    fn test_unknown_eeprom_grows_when_used() {
        let mut pif = Pif::new();
        pif.set_eeprom_type(EepromType::Eeprom4K, true);
        pif.grow_eeprom(63);
        assert_eq!(pif.eeprom().unwrap().len(), 512);
        pif.write_eeprom_block(0x7C0, 2, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(pif.eeprom_dirty());
        pif.grow_eeprom(64);
        let data = pif.eeprom().unwrap();
        assert_eq!((data.len(), data[16], data[2047]), (2048, 1, 0xFF));

        pif.set_eeprom_type(EepromType::Eeprom4K, false);
        pif.grow_eeprom(64);
        assert_eq!(pif.eeprom().unwrap().len(), 512);
    }

    // -----------------------------------------------------------------------
    // Controller pak (mempak) tests
    // -----------------------------------------------------------------------

    /// Encode a pak address as libultra does: aligned address | CRC-5.
    fn pak_addr(addr: u16) -> (u8, u8) {
        let a = addr & !0x1F;
        let v = a | address_crc(a) as u16;
        ((v >> 8) as u8, v as u8)
    }

    /// Run one status query so the "pak inserted" latch is cleared.
    fn clear_latch(pif: &mut Pif) {
        pif.write_ram(0x7C0, 1);
        pif.write_ram(0x7C1, 3);
        pif.write_ram(0x7C2, 0x00);
        pif.write_ram(0x7C6, 0xFE);
        exec(pif);
    }

    fn pak_write_cmd(pif: &mut Pif, addr: u16, data: &[u8; 32]) -> u8 {
        let (hi, lo) = pak_addr(addr);
        pif.write_ram(0x7C0, 35);
        pif.write_ram(0x7C1, 1);
        pif.write_ram(0x7C2, 0x03);
        pif.write_ram(0x7C3, hi);
        pif.write_ram(0x7C4, lo);
        for (i, &b) in data.iter().enumerate() {
            pif.write_ram(0x7C5 + i as u32, b);
        }
        pif.write_ram(0x7E6, 0xFE);
        exec(pif);
        pif.read_ram(0x7E5)
    }

    fn pak_read_cmd(pif: &mut Pif, addr: u16) -> ([u8; 32], u8) {
        let (hi, lo) = pak_addr(addr);
        pif.write_ram(0x7C0, 3);
        pif.write_ram(0x7C1, 33);
        pif.write_ram(0x7C2, 0x02);
        pif.write_ram(0x7C3, hi);
        pif.write_ram(0x7C4, lo);
        pif.write_ram(0x7E6, 0xFE);
        exec(pif);
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = pif.read_ram(0x7C5 + i as u32);
        }
        (out, pif.read_ram(0x7E5))
    }

    #[test]
    fn test_mempak_default_state() {
        let pif = Pif::new();
        // Each slot has a formatted Controller Pak by default
        for channel in 0..4 {
            assert_eq!(
                pif.save_mempak(channel).unwrap(),
                ControllerPak::formatted().image()
            );
        }
    }

    #[test]
    fn test_mempak_read_write_round_trip() {
        let mut pif = Pif::new();
        clear_latch(&mut pif);

        let mut data = [0u8; 32];
        for (i, b) in data.iter_mut().enumerate() {
            *b = (i + 1) as u8;
        }
        let crc = pak_write_cmd(&mut pif, 0x0320, &data);
        assert_eq!(crc, data_crc(&data));
        assert!(pif.controller_pak(0).unwrap().is_dirty());

        let (out, crc) = pak_read_cmd(&mut pif, 0x0320);
        assert_eq!(out, data);
        assert_eq!(crc, data_crc(&data));
        assert_eq!(&pif.save_mempak(0).unwrap()[0x320..0x340], &data);
    }

    #[test]
    fn test_mempak_bad_address_crc_fails() {
        let mut pif = Pif::new();
        clear_latch(&mut pif);
        pif.write_ram(0x7C0, 3);
        pif.write_ram(0x7C1, 33);
        pif.write_ram(0x7C2, 0x02);
        pif.write_ram(0x7C3, 0x00);
        pif.write_ram(0x7C4, 0x20 | 0x1F); // wrong CRC for 0x0020
        exec(&mut pif);
        // No data, inverted data CRC
        assert_eq!(pif.read_ram(0x7E5), data_crc(&[0u8; 32]) ^ 0xFF);
    }

    #[test]
    fn test_no_pak_reports_inverted_crc() {
        let mut pif = Pif::new();
        pif.set_mempak_enabled(0, false);
        clear_latch(&mut pif);
        assert_eq!(pif.read_ram(0x7C5), 0x02);
        let (_, crc) = pak_read_cmd(&mut pif, 0x0000);
        assert_eq!(crc, 0xFF);
        let crc = pak_write_cmd(&mut pif, 0x8000, &[0xFE; 32]);
        assert_eq!(crc, data_crc(&[0xFE; 32]) ^ 0xFF);
    }

    #[test]
    fn test_mempak_is_not_a_rumble_pak() {
        // libultra's osMotorInit probe: write 0xFE then 0x80 to 0x8000 and
        // read it back; a Rumble Pak answers 0x80, a Controller Pak does not.
        let mut pif = Pif::new();
        clear_latch(&mut pif);
        let before = pif.save_mempak(0).unwrap();
        pak_write_cmd(&mut pif, 0x8000, &[0xFE; 32]);
        pak_write_cmd(&mut pif, 0x8000, &[0x80; 32]);
        let (out, _) = pak_read_cmd(&mut pif, 0x8000);
        assert_ne!(out[31], 0x80);
        assert_eq!(pif.save_mempak(0).unwrap(), before);
    }

    #[test]
    fn test_rumble_pak() {
        let mut pif = Pif::new();
        let saves = pif.save_mempak(0).unwrap();
        clear_latch(&mut pif);
        pif.set_accessory(0, AccessoryKind::RumblePak);
        // The game has to notice the exchange first
        let crc = pak_write_cmd(&mut pif, 0xC000, &[1; 32]);
        assert_eq!(crc, data_crc(&[1; 32]) ^ 0xFF);
        clear_latch(&mut pif);

        pak_write_cmd(&mut pif, 0x8000, &[0x80; 32]);
        assert_eq!(pak_read_cmd(&mut pif, 0x8000).0, [0x80; 32]);
        assert!(!pif.is_rumbling(0));
        let crc = pak_write_cmd(&mut pif, 0xC000, &[1; 32]);
        assert_eq!(crc, data_crc(&[1; 32]));
        assert!(pif.is_rumbling(0) && !pif.is_rumbling(1));
        pak_write_cmd(&mut pif, 0xC000, &[0; 32]);
        assert!(!pif.is_rumbling(0));

        // The Controller Pak still has its data
        pak_write_cmd(&mut pif, 0, &[0x55; 32]);
        assert_eq!(pif.save_mempak(0).unwrap(), saves);
        pif.set_accessory(0, AccessoryKind::ControllerPak);
        assert!(matches!(pif.pak(0), Some(Accessory::ControllerPak(_))));
    }

    #[test]
    fn test_mempak_load_save() {
        let mut pif = Pif::new();
        let pattern: Vec<u8> = (0..CONTROLLER_PAK_SIZE).map(|i| (i & 0xFF) as u8).collect();
        pif.load_mempak(0, pattern.clone()).unwrap();
        assert_eq!(pif.save_mempak(0).unwrap(), pattern);
    }

    #[test]
    fn test_mempak_size_mismatch() {
        let mut pif = Pif::new();
        assert!(pif.load_mempak(0, vec![0u8; 1024]).is_err());
    }

    #[test]
    fn test_controller_info_pak_status() {
        let mut pif = Pif::new();

        pif.write_ram(0x7C0, 1); // T=1
        pif.write_ram(0x7C1, 3); // R=3
        pif.write_ram(0x7C2, 0x00); // cmd 0x00 (info)
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C3), 0x05);
        assert_eq!(pif.read_ram(0x7C4), 0x00);
        // First status after power-on: pak inserted (latched)
        assert_eq!(pif.read_ram(0x7C5), 0x03);
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C5), 0x01);

        pif.set_mempak_enabled(0, false);
        exec(&mut pif);
        assert_eq!(pif.read_ram(0x7C5), 0x02); // no pak
    }
}

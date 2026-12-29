//! Cartridges: ROM, save RAM and the controller that switches their banks

mod camera;
mod clock;
mod eeprom;
mod huc3;
mod unlicensed;

use camera::Camera;
use clock::Clock;
use eeprom::Eeprom;
use huc3::Huc3;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use unlicensed::{Rocket, Sachen};

const ROM_BANK: usize = 0x4000;
const RAM_BANK: usize = 0x2000;

/// Dots in a second
const DOTS_PER_SECOND: u32 = 1 << 22;

/// Seconds since 1970, for clocks that go on while the console is off
fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// The controller with its registers
#[derive(Debug, Clone, Serialize, Deserialize)]
enum Mapper {
    /// ROM and perhaps RAM without any banks
    None,
    Mbc1 {
        bank: u8,
        upper: u8,
        is_advanced: bool,
        /// Bits of `bank` that are connected: 4 on cartridges with several games
        width: u8,
    },
    Mbc2 {
        bank: u8,
    },
    Mbc3 {
        bank: u8,
        ram_bank: u8,
        clock: Option<Clock>,
    },
    Mbc5 {
        bank: u16,
        ram_bank: u8,
        has_motor: bool,
    },
    Mbc7 {
        bank: u8,
        is_second_enabled: bool,
        eeprom: Eeprom,
        /// The position was erased and can be stored again.
        is_ready: bool,
        /// Stored position of the cartridge
        position: [u16; 2],
    },
    /// Menu that chooses a part of the ROM for a game
    Mmm01 {
        is_mapped: bool,
        bank: u8,
        bank_middle: u8,
        bank_upper: u8,
        /// Bits of the bank that the game cannot change
        bank_mask: u8,
        ram_bank: u8,
        ram_bank_upper: u8,
        ram_bank_mask: u8,
        is_advanced: bool,
        is_mode_locked: bool,
        is_multiplexed: bool,
    },
    Huc1 {
        bank: u8,
        ram_bank: u8,
        is_infrared: bool,
    },
    Huc3(Huc3),
    Camera(Camera),
    Rocket(Rocket),
    Sachen(Sachen),
}

/// Registers of a cartridge, for save states
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartridgeState {
    mapper: Mapper,
    is_ram_enabled: bool,
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    dots: u32,
}

#[derive(Debug)]
pub struct Cartridge {
    rom: Vec<u8>,
    /// RAM, followed by the registers of a clock as they go into the save file
    ram: Vec<u8>,
    ram_size: usize,
    mapper: Mapper,
    is_ram_enabled: bool,
    has_battery: bool,
    /// The RAM was written to since it was saved.
    is_changed: bool,
    /// Dots into the current second
    dots: u32,
    /// Tilt of the cartridge to the right and down, -1 to 1
    pub tilt: [f32; 2],
    /// The motor was on at some time since [`Cartridge::start_frame`].
    has_rumbled: bool,
}

/// Whether the ROM is a collection with a menu in the first 256 KB, with a
/// complete game after it
fn is_mbc1_collection(rom: &[u8]) -> bool {
    let logo = |bank: usize| rom.get(bank * ROM_BANK..)?.get(0x104..0x134);
    rom.len() == 0x10_0000 && logo(0).is_some() && logo(0) == logo(0x10)
}

/// Whether the ROM begins with a game and ends with the menu for an MMM01
fn is_mmm01(rom: &[u8]) -> bool {
    let Some(menu) = rom.len().checked_sub(0x8000) else {
        return false;
    };
    menu > 0 && rom[menu + 0x104..][..0x30] == rom[0x104..][..0x30] && {
        matches!(rom[menu + 0x147], 0x0B..=0x0D)
    }
}

impl Cartridge {
    /// Insert an image. None if it is too small for a header.
    pub fn new(data: &[u8]) -> Option<Self> {
        if data.len() < 0x150 {
            return None;
        }
        let mut rom = data.to_vec();
        let size = rom.len().next_power_of_two().max(0x8000);
        rom.resize(size, 0xFF);

        let header = if is_mmm01(&rom) { size - 0x8000 } else { 0 };
        let kind = rom[header + 0x147];
        let ram_size = match (kind, rom[header + 0x149]) {
            (0x05 | 0x06, _) => 0x200,
            (0x22, _) => 0,
            (0xFC, _) => 0x20000,
            (_, 1) => 0x800,
            (_, 2) => 0x2000,
            (_, 3) => 0x8000,
            (_, 4) => 0x20000,
            (_, 5) => 0x10000,
            _ => 0,
        };
        let mapper = match kind {
            _ if unlicensed::is_sachen(&rom) => Mapper::Sachen(Sachen::new()),
            0x01..=0x03 => Mapper::Mbc1 {
                bank: 1,
                upper: 0,
                is_advanced: false,
                width: if is_mbc1_collection(&rom) { 4 } else { 5 },
            },
            0x05 | 0x06 => Mapper::Mbc2 { bank: 1 },
            0x0B..=0x0D => Mapper::Mmm01 {
                is_mapped: false,
                bank: 0,
                bank_middle: 0,
                bank_upper: 0,
                bank_mask: 0,
                ram_bank: 0,
                ram_bank_upper: 0,
                ram_bank_mask: 0,
                is_advanced: false,
                is_mode_locked: false,
                is_multiplexed: false,
            },
            0x0F..=0x13 => Mapper::Mbc3 {
                bank: 1,
                ram_bank: 0,
                clock: (kind <= 0x10).then(Clock::default),
            },
            0x19..=0x1E => Mapper::Mbc5 {
                bank: 1,
                ram_bank: 0,
                has_motor: kind >= 0x1C,
            },
            0x22 => Mapper::Mbc7 {
                bank: 1,
                is_second_enabled: false,
                eeprom: Eeprom::default(),
                is_ready: false,
                position: [0x8000; 2],
            },
            0x97 | 0x99 => Mapper::Rocket(Rocket::new()),
            0xFC => Mapper::Camera(Camera::new()),
            0xFE => Mapper::Huc3(Huc3::new()),
            0xFF => Mapper::Huc1 {
                bank: 1,
                ram_bank: 0,
                is_infrared: false,
            },
            _ => Mapper::None,
        };
        let has_battery = matches!(
            kind,
            0x03 | 0x06
                | 0x09
                | 0x0D
                | 0x0F
                | 0x10
                | 0x13
                | 0x1B
                | 0x1E
                | 0x22
                | 0xFC
                | 0xFE
                | 0xFF
        );
        let mut cartridge = Self {
            rom,
            ram: vec![0xFF; ram_size],
            ram_size,
            mapper,
            is_ram_enabled: false,
            has_battery,
            is_changed: false,
            dots: 0,
            tilt: [0.0; 2],
            has_rumbled: false,
        };
        cartridge.store_clock();
        Some(cartridge)
    }

    /// A byte of the header, as the console sees it
    fn header(&self, address: usize) -> u8 {
        match self.mapper {
            Mapper::Sachen(_) => self.rom[unlicensed::swap_lines(address)],
            _ => self.rom[address],
        }
    }

    /// Upper bit: the cartridge knows the Game Boy Color.
    pub fn color_flag(&self) -> u8 {
        self.header(0x143)
    }

    pub fn logo(&self) -> Vec<u8> {
        (0x104..0x134).map(|n| self.header(n)).collect()
    }

    pub fn header_checksum(&self) -> u8 {
        self.header(0x14D)
    }

    /// The boot ROM of the Game Boy Color finds colours for old games of Nintendo
    /// with the sum of the letters in the title.
    pub fn title_sum(&self) -> u8 {
        let is_nintendo = match self.header(0x14B) {
            0x33 => [0x144, 0x145].map(|n| self.header(n)) == *b"01",
            licensee => licensee == 1,
        };
        if is_nintendo {
            (0x134..0x144).fold(0, |sum, n| sum.wrapping_add(self.header(n)))
        } else {
            0
        }
    }

    /// Turn the console off and on. RAM, EEPROM and the clock keep running.
    pub fn power_cycle(&mut self) {
        let is_changed = self.is_changed;
        let ram = std::mem::take(&mut self.ram);
        let rom = std::mem::take(&mut self.rom);
        if let Some(mut new) = Self::new(&rom) {
            match (&mut new.mapper, &self.mapper) {
                (Mapper::Mbc3 { clock: new, .. }, Mapper::Mbc3 { clock, .. }) => {
                    *new = clock.clone();
                }
                (Mapper::Huc3(new), Mapper::Huc3(old)) => *new = old.clone(),
                (Mapper::Mbc7 { eeprom: new, .. }, Mapper::Mbc7 { eeprom, .. }) => {
                    *new = eeprom.clone();
                }
                _ => {}
            }
            new.ram = ram;
            new.is_changed = is_changed;
            new.tilt = self.tilt;
            *self = new;
        }
    }

    // --- ROM ---

    #[inline]
    pub fn read_rom(&self, address: u16) -> u8 {
        let is_lower = address < 0x4000;
        let bank = match &self.mapper {
            Mapper::Rocket(rocket) => rocket.bank(is_lower),
            Mapper::Sachen(sachen) => {
                let address = unlicensed::swap_lines(address as usize);
                let index = (sachen.bank(is_lower) * ROM_BANK) | (address & (ROM_BANK - 1));
                return self.rom[index & (self.rom.len() - 1)];
            }
            _ if is_lower && !matches!(self.mapper, Mapper::Mbc1 { .. } | Mapper::Mmm01 { .. }) => {
                0
            }
            Mapper::None => 1,
            Mapper::Mbc1 {
                bank,
                upper,
                is_advanced,
                width,
            } => {
                let upper = (*upper as usize) << width;
                if !is_lower {
                    upper | *bank as usize & ((1 << width) - 1)
                } else if *is_advanced {
                    upper
                } else {
                    0
                }
            }
            Mapper::Mbc2 { bank } | Mapper::Mbc3 { bank, .. } | Mapper::Mbc7 { bank, .. } => {
                *bank as usize
            }
            Mapper::Mbc5 { bank, .. } => *bank as usize,
            Mapper::Mmm01 {
                is_mapped,
                bank,
                bank_middle,
                bank_upper,
                bank_mask,
                ram_bank,
                ram_bank_upper: _,
                ram_bank_mask,
                is_advanced,
                is_multiplexed,
                ..
            } => {
                let last = self.rom.len() / ROM_BANK - 2;
                if !is_mapped {
                    last | !is_lower as usize
                } else {
                    let low = if is_lower {
                        bank & bank_mask << 1
                    } else if bank & !(bank_mask << 1) & 0x1F == 0 {
                        bank | 1
                    } else {
                        *bank
                    };
                    let middle = if !is_multiplexed {
                        *bank_middle
                    } else if is_lower && !is_advanced {
                        ram_bank & ram_bank_mask
                    } else {
                        *ram_bank
                    };
                    (*bank_upper as usize) << 7 | (middle as usize) << 5 | low as usize
                }
            }
            Mapper::Huc1 { bank, .. } => *bank as usize,
            Mapper::Huc3(huc3) => huc3.bank as usize,
            Mapper::Camera(camera) => camera.bank as usize,
        };
        let index = (bank * ROM_BANK) | (address as usize & (ROM_BANK - 1));
        self.rom[index & (self.rom.len() - 1)]
    }

    /// Write to the registers of the controller.
    pub fn write_rom(&mut self, address: u16, val: u8) {
        let is_enable = val & 15 == 0x0A;
        let area = address >> 13;
        match &mut self.mapper {
            Mapper::None => {}
            Mapper::Mbc1 {
                bank,
                upper,
                is_advanced,
                ..
            } => match area {
                0 => self.is_ram_enabled = is_enable,
                1 => *bank = (val & 0x1F).max(1),
                2 => *upper = val & 3,
                _ => *is_advanced = val & 1 != 0,
            },
            Mapper::Mbc2 { bank } => match address {
                0x4000.. => {}
                _ if address & 0x100 != 0 => *bank = (val & 15).max(1),
                _ => self.is_ram_enabled = is_enable,
            },
            Mapper::Mbc3 {
                bank,
                ram_bank,
                clock,
            } => match area {
                0 => self.is_ram_enabled = is_enable,
                1 => *bank = val.max(1),
                2 => *ram_bank = val & 15,
                _ => {
                    if let Some(clock) = clock {
                        clock.latch(val);
                    }
                }
            },
            Mapper::Mbc5 { bank, ram_bank, .. } => match address >> 12 {
                0 | 1 => self.is_ram_enabled = val == 0x0A,
                2 => *bank = *bank & 0x100 | val as u16,
                3 => *bank = *bank & 0xFF | (val as u16 & 1) << 8,
                4 | 5 => {
                    *ram_bank = val & 15;
                    self.has_rumbled |= self.is_rumbling();
                }
                _ => {}
            },
            Mapper::Mbc7 {
                bank,
                is_second_enabled,
                ..
            } => match area {
                0 => self.is_ram_enabled = is_enable,
                1 => *bank = val & 0x7F,
                2 => *is_second_enabled = val == 0x40,
                _ => {}
            },
            Mapper::Mmm01 {
                is_mapped,
                bank,
                bank_middle,
                bank_upper,
                bank_mask,
                ram_bank,
                ram_bank_upper,
                ram_bank_mask,
                is_advanced,
                is_mode_locked,
                is_multiplexed,
            } => match area {
                0 => {
                    self.is_ram_enabled = is_enable;
                    if !*is_mapped {
                        *ram_bank_mask = val >> 4 & 3;
                        *is_mapped = val & 0x40 != 0;
                    }
                }
                1 => {
                    let locked = *bank_mask << 1;
                    *bank = *bank & locked | val & 0x1F & !locked;
                    if !*is_mapped {
                        *bank_middle = val >> 5 & 3;
                    }
                }
                2 => {
                    *ram_bank = *ram_bank & *ram_bank_mask | val & 3 & !*ram_bank_mask;
                    if !*is_mapped {
                        *ram_bank_upper = val >> 2 & 3;
                        *bank_upper = val >> 4 & 3;
                        *is_mode_locked = val & 0x40 != 0;
                    }
                }
                _ => {
                    if !*is_mode_locked {
                        *is_advanced = val & 1 != 0;
                    }
                    if !*is_mapped {
                        *bank_mask = val >> 2 & 15;
                        *is_multiplexed = val & 0x40 != 0;
                    }
                }
            },
            Mapper::Huc1 {
                bank,
                ram_bank,
                is_infrared,
            } => match area {
                0 => *is_infrared = val & 15 == 0x0E,
                1 => *bank = (val & 0x3F).max(1),
                2 => *ram_bank = val & 3,
                _ => {}
            },
            Mapper::Huc3(huc3) => match area {
                0 => huc3.mode = val & 15,
                1 => huc3.bank = val & 0x7F,
                2 => huc3.ram_bank = val & 15,
                _ => {}
            },
            Mapper::Camera(camera) => match area {
                0 => self.is_ram_enabled = is_enable,
                1 => camera.bank = val & 0x3F,
                2 => camera.ram_bank = val & 0x1F,
                _ => {}
            },
            Mapper::Rocket(rocket) => rocket.write(address, val),
            Mapper::Sachen(sachen) => sachen.write(address, val),
        }
    }

    // --- RAM ---

    /// Place in the RAM of the chosen bank
    fn ram_index(&self, address: u16) -> Option<usize> {
        let bank = match &self.mapper {
            Mapper::None
            | Mapper::Mbc2 { .. }
            | Mapper::Mbc7 { .. }
            | Mapper::Rocket(_)
            | Mapper::Sachen(_) => 0,
            Mapper::Mbc1 {
                upper, is_advanced, ..
            } => upper * *is_advanced as u8,
            Mapper::Mbc3 { ram_bank, .. } => *ram_bank,
            Mapper::Mbc5 {
                ram_bank,
                has_motor,
                ..
            } => ram_bank & if *has_motor { 7 } else { 15 },
            Mapper::Mmm01 {
                bank_middle,
                ram_bank,
                ram_bank_upper,
                ram_bank_mask,
                is_advanced,
                is_multiplexed,
                ..
            } => {
                let low = if *is_multiplexed {
                    *bank_middle
                } else if *is_advanced {
                    *ram_bank
                } else {
                    ram_bank & ram_bank_mask
                };
                ram_bank_upper << 2 | low
            }
            Mapper::Huc1 { ram_bank, .. } => *ram_bank,
            Mapper::Huc3(huc3) => huc3.ram_bank,
            Mapper::Camera(camera) => camera.ram_bank & 15,
        };
        let index = (bank as usize * RAM_BANK) | (address as usize & (RAM_BANK - 1));
        (self.ram_size > 0).then(|| index & (self.ram_size - 1))
    }

    pub fn read_ram(&self, address: u16) -> u8 {
        let is_enabled = self.is_ram_enabled;
        match &self.mapper {
            Mapper::None | Mapper::Rocket(_) | Mapper::Sachen(_) => {}
            Mapper::Mbc2 { .. } if is_enabled => {
                return 0xF0 | self.ram[address as usize & 0x1FF];
            }
            Mapper::Mbc3 {
                ram_bank: number @ 8..,
                clock,
                ..
            } => {
                let clock = clock.as_ref().filter(|_| is_enabled);
                return clock.map_or(0xFF, |clock| clock.read(*number));
            }
            Mapper::Mbc7 {
                is_second_enabled,
                eeprom,
                position,
                ..
            } => {
                if !is_enabled || !is_second_enabled || address >= 0xB000 {
                    return 0xFF;
                }
                let [x, y] = position.map(u16::to_le_bytes);
                return match address >> 4 & 15 {
                    2 => x[0],
                    3 => x[1],
                    4 => y[0],
                    5 => y[1],
                    6 => 0,
                    8 => eeprom.read(),
                    _ => 0xFF,
                };
            }
            // No light is received.
            Mapper::Huc1 { is_infrared, .. } => {
                if *is_infrared {
                    return 0xC0;
                }
            }
            Mapper::Huc3(huc3) => {
                if let Some(val) = huc3.read() {
                    return val;
                }
            }
            Mapper::Camera(camera) => {
                if camera.ram_bank & 0x10 != 0 {
                    return camera.read(address);
                }
                // The RAM can be read without being enabled, but not while a
                // picture is taken.
                if camera.is_busy() {
                    return 0;
                }
            }
            _ if !is_enabled => return 0xFF,
            _ => {}
        }
        self.ram_index(address)
            .map_or(0xFF, |index| self.ram[index])
    }

    pub fn write_ram(&mut self, address: u16, val: u8) {
        let is_enabled = self.is_ram_enabled;
        match &mut self.mapper {
            Mapper::None | Mapper::Rocket(_) | Mapper::Sachen(_) => {}
            Mapper::Mbc3 {
                ram_bank: number @ 8..,
                clock,
                ..
            } => {
                if let Some(clock) = clock.as_mut().filter(|_| is_enabled) {
                    if *number == 8 {
                        self.dots = 0;
                    }
                    clock.write(*number, val);
                    self.store_clock();
                    self.is_changed = true;
                }
                return;
            }
            Mapper::Mbc7 {
                is_second_enabled,
                eeprom,
                is_ready,
                position,
                ..
            } => {
                if !is_enabled || !*is_second_enabled || address >= 0xB000 {
                    return;
                }
                match address >> 4 & 15 {
                    0 if val == 0x55 => {
                        *is_ready = true;
                        *position = [0x8000; 2];
                    }
                    1 if val == 0xAA && *is_ready => {
                        *is_ready = false;
                        // The value for gravity is about 0x70.
                        let axis = |tilt: f32| (0x81D0 as f32 - tilt * 0x70 as f32) as u16;
                        *position = self.tilt.map(axis);
                    }
                    8 => self.is_changed |= eeprom.write(val),
                    _ => {}
                }
                self.store_clock();
                return;
            }
            Mapper::Huc1 { is_infrared, .. } => {
                if *is_infrared {
                    return;
                }
            }
            Mapper::Huc3(huc3) => {
                if !huc3.is_ram_writable() {
                    if huc3.write(val) {
                        self.store_clock();
                        self.is_changed = true;
                    }
                    return;
                }
            }
            Mapper::Camera(camera) => {
                if camera.ram_bank & 0x10 != 0 {
                    camera.write(address, val);
                    return;
                }
                if !is_enabled || camera.is_busy() {
                    return;
                }
            }
            _ if !is_enabled => return,
            _ => {}
        }
        if let Some(index) = self.ram_index(address) {
            let val = match self.mapper {
                Mapper::Mbc2 { .. } => 0xF0 | val,
                _ => val,
            };
            self.is_changed |= self.ram[index] != val;
            self.ram[index] = val;
        }
    }

    /// The motor of the cartridge shook the console during the frame. Games switch
    /// it on and off quickly for a weaker effect.
    pub fn has_rumbled(&self) -> bool {
        self.has_rumbled
    }

    pub fn start_frame(&mut self) {
        self.has_rumbled = self.is_rumbling();
    }

    /// The motor is on.
    fn is_rumbling(&self) -> bool {
        matches!(self.mapper, Mapper::Mbc5 { ram_bank, has_motor: true, .. } if ram_bank & 8 != 0)
    }

    // --- Time ---

    /// Run for a number of dots.
    pub fn run(&mut self, dots: u32) {
        if let Mapper::Camera(camera) = &mut self.mapper {
            if let Some(picture) = camera.run(dots) {
                self.ram[0x100..][..picture.len()].copy_from_slice(&picture);
            }
        }
        self.dots += dots;
        while self.dots >= DOTS_PER_SECOND {
            self.dots -= DOTS_PER_SECOND;
            match &mut self.mapper {
                Mapper::Mbc3 {
                    clock: Some(clock), ..
                } => clock.count_second(),
                Mapper::Huc3(huc3) => huc3.count_second(),
                _ => continue,
            }
            self.store_clock();
        }
    }

    // --- Save file ---

    /// The cartridge keeps something while the console is off.
    pub fn has_battery(&self) -> bool {
        self.has_battery
    }

    /// Renew what follows the RAM in the save file.
    fn store_clock(&mut self) {
        self.ram.truncate(self.ram_size);
        match &self.mapper {
            Mapper::Mbc3 {
                clock: Some(clock), ..
            } => self.ram.extend(clock.save(unix_time())),
            Mapper::Huc3(huc3) => self.ram.extend(huc3.save(unix_time())),
            Mapper::Mbc7 { eeprom, .. } => self.ram.extend(eeprom.save()),
            _ => {}
        }
    }

    /// Load a save file.
    pub fn load_save(&mut self, data: &[u8]) {
        let count = data.len().min(self.ram_size);
        self.ram[..count].copy_from_slice(&data[..count]);
        let rest = &data[count..];
        match &mut self.mapper {
            Mapper::Mbc3 {
                clock: Some(clock), ..
            } => clock.load(rest, unix_time()),
            Mapper::Huc3(huc3) => huc3.load(rest, unix_time()),
            Mapper::Mbc7 { eeprom, .. } => eeprom.load(rest),
            _ => {}
        }
        self.store_clock();
        self.is_changed = false;
    }

    /// The contents of the save file, if they have changed
    pub fn modified_save(&self) -> Option<&[u8]> {
        (self.has_battery && self.is_changed).then_some(&self.ram)
    }

    pub fn mark_saved(&mut self) {
        self.is_changed = false;
    }

    pub fn state(&self) -> CartridgeState {
        CartridgeState {
            mapper: self.mapper.clone(),
            is_ram_enabled: self.is_ram_enabled,
            ram: self.ram.clone(),
            dots: self.dots,
        }
    }

    /// False if the state is from a different cartridge.
    pub fn set_state(&mut self, state: CartridgeState) -> bool {
        let kind = std::mem::discriminant;
        if state.ram.len() != self.ram.len() || kind(&state.mapper) != kind(&self.mapper) {
            return false;
        }
        // After the RAM is the EEPROM, or a clock, which always differs.
        let compared = match self.mapper {
            Mapper::Mbc7 { .. } => self.ram.len(),
            _ => self.ram_size,
        };
        self.is_changed |= self.ram[..compared] != state.ram[..compared];
        self.mapper = state.mapper;
        self.is_ram_enabled = state.is_ram_enabled;
        self.ram = state.ram;
        self.dots = state.dots;
        true
    }
}

#[cfg(test)]
mod tests;

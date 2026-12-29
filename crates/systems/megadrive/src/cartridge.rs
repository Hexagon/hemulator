//! Cartridges: ROM, bank switching, save RAM and serial EEPROM

use crate::eeprom::SerialEeprom;
use crate::j_cart::JCart;
use crate::svp::Svp;
use emu_core::eeprom_24c::Eeprom24c;
use serde::{Deserialize, Serialize};

/// Size of the banks that the mapper of Super Street Fighter 2 switches
const BANK_SIZE: usize = 0x8_0000;
/// First address behind the ROM of a cartridge with an SVP
const SVP_START: u32 = 0x20_0000;
/// Largest ROM that needs no mapper
const UNBANKED_SIZE: usize = 0x40_0000;

/// Part of the world a console was made for. It decides the video standard, and
/// games look at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Region {
    /// NTSC, Japanese
    Japan,
    /// NTSC, sold as Genesis
    #[default]
    Americas,
    /// PAL
    Europe,
}

impl emu_core::options::OptionValue for Region {
    fn choices() -> Vec<Self> {
        vec![Self::Japan, Self::Americas, Self::Europe]
    }

    fn label(self) -> String {
        match self {
            Self::Japan => "Japan (NTSC)",
            Self::Americas => "America (NTSC)",
            Self::Europe => "Europe (PAL)",
        }
        .into()
    }
}

impl Region {
    pub fn is_pal(self) -> bool {
        self == Region::Europe
    }
}

/// Which bytes of a word the save RAM has
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Lanes {
    Even,
    Odd,
    Both,
}

#[derive(Debug, Clone)]
struct SaveRam {
    start: u32,
    end: u32,
    lanes: Lanes,
    /// The bytes that exist, in the order of their addresses
    data: Vec<u8>,
    is_modified: bool,
    /// The header of the game says that there is save RAM.
    is_declared: bool,
}

impl SaveRam {
    /// Find out from the header what the cartridge has.
    fn detect(rom: &[u8]) -> Option<Self> {
        let long = |at: usize| {
            let bytes = rom.get(at..at + 4)?;
            Some(u32::from_be_bytes(bytes.try_into().ok()?))
        };
        if let Some(&[b'R', b'A', kind, _]) = rom.get(0x1B0..0x1B4) {
            let lanes = match kind >> 3 & 3 {
                2 => Lanes::Even,
                3 => Lanes::Odd,
                _ => Lanes::Both,
            };
            let (start, end) = (long(0x1B4)?, long(0x1B8)?);
            let is_valid =
                (0x20_0000..0x40_0000).contains(&start) && end >= start && end - start < 0x10_0000;
            if is_valid {
                return Some(Self::new(start & !1, end | 1, lanes, true));
            }
        }
        // Many games without a proper header have RAM in the usual place. If a
        // game never writes to it, nobody will notice.
        (rom.len() <= 0x20_0000).then(|| Self::new(0x20_0000, 0x20_FFFF, Lanes::Both, false))
    }

    fn new(start: u32, end: u32, lanes: Lanes, is_declared: bool) -> Self {
        let size = (end - start) as usize + 1;
        let size = if lanes == Lanes::Both { size } else { size / 2 };
        Self {
            start,
            end,
            lanes,
            data: vec![0xFF; size],
            is_modified: false,
            is_declared,
        }
    }

    fn index(&self, addr: u32) -> Option<usize> {
        let offset = (addr - self.start) as usize;
        match (self.lanes, addr & 1) {
            (Lanes::Both, _) => Some(offset),
            (Lanes::Even, 0) | (Lanes::Odd, 1) => Some(offset / 2),
            _ => None,
        }
    }
}

/// State of a cartridge for save states. The ROM is not part of it.
#[derive(Debug, Serialize, Deserialize)]
pub struct CartridgeState {
    banks: [u8; 8],
    is_ram_visible: bool,
    is_ram_protected: bool,
    ram: Vec<u8>,
    /// Not in states of version 0.0.47 and older
    eeprom: Option<Eeprom24c>,
    /// Select line of a J-Cart. Not in states of version 0.0.47 and older
    #[serde(default)]
    j_cart_is_selected: bool,
    #[serde(default)]
    svp: Option<Svp>,
}

#[derive(Debug, Clone)]
pub struct Cartridge {
    rom: Vec<u8>,
    /// Number that address lines beyond the ROM are cut to
    mirror_mask: usize,
    has_mapper: bool,
    banks: [u8; 8],
    save_ram: Option<SaveRam>,
    eeprom: Option<SerialEeprom>,
    j_cart: Option<JCart>,
    svp: Option<Svp>,
    is_ram_visible: bool,
    is_ram_protected: bool,
}

impl Cartridge {
    pub fn new(data: &[u8]) -> Self {
        let mut rom = deinterleave(data).unwrap_or_else(|| data.to_vec());
        if !rom.len().is_multiple_of(2) {
            rom.push(0xFF);
        }
        let eeprom = SerialEeprom::detect(&rom);
        let svp = Svp::detect(&rom);
        let save_ram = if eeprom.is_some() || svp.is_some() {
            None
        } else {
            SaveRam::detect(&rom)
        };
        let has_mapper =
            rom.len() > UNBANKED_SIZE || rom.get(0x100..0x108) == Some(b"SEGA SSF".as_slice());
        Self {
            mirror_mask: rom.len().next_power_of_two() - 1,
            has_mapper,
            banks: [0, 1, 2, 3, 4, 5, 6, 7],
            // A smaller ROM leaves the place to the RAM for good.
            is_ram_visible: save_ram
                .as_ref()
                .is_some_and(|ram| ram.start as usize >= rom.len()),
            is_ram_protected: false,
            save_ram,
            eeprom,
            j_cart: JCart::detect(&rom),
            svp,
            rom,
        }
    }

    /// Put the mapper back into the state at power on. RAM keeps its contents.
    pub fn reset(&mut self) {
        self.banks = [0, 1, 2, 3, 4, 5, 6, 7];
        self.is_ram_protected = false;
        if let Some(eeprom) = &mut self.eeprom {
            eeprom.power_cycle();
        }
        if let Some(svp) = &mut self.svp {
            svp.reset();
        }
        self.is_ram_visible = self
            .save_ram
            .as_ref()
            .is_some_and(|ram| ram.start as usize >= self.rom.len());
    }

    /// Region from the header. A game for several regions gets the first of
    /// Americas, Japan and Europe, because most games were made for NTSC.
    pub fn region(&self) -> Region {
        let Some(field) = self.rom.get(0x1F0..0x1F3) else {
            return Region::default();
        };
        // Newer games have one digit, whose bits are regions.
        let digit = (field[0] as char).to_digit(16);
        let has_letter = |letter: u8| field.contains(&letter);
        let bits = match digit {
            Some(bits) if field[1] == b' ' || field[1] == 0 => match field[0] {
                // This was the letter for Europe first.
                b'E' => 8,
                _ => bits,
            },
            _ => {
                (has_letter(b'J') as u32)
                    | (has_letter(b'U') as u32) << 2
                    | (has_letter(b'E') as u32) << 3
            }
        };
        if bits & 4 != 0 {
            Region::Americas
        } else if bits & 3 != 0 {
            Region::Japan
        } else if bits & 8 != 0 {
            Region::Europe
        } else {
            Region::default()
        }
    }

    fn rom_index(&self, addr: u32) -> usize {
        let addr = addr as usize & 0x3F_FFFF;
        let addr = if self.has_mapper {
            self.banks[addr / BANK_SIZE] as usize * BANK_SIZE + addr % BANK_SIZE
        } else {
            addr
        };
        addr & self.mirror_mask
    }

    fn ram_at(&self, addr: u32) -> Option<&SaveRam> {
        self.save_ram
            .as_ref()
            .filter(|ram| self.is_ram_visible && (ram.start..=ram.end).contains(&addr))
    }

    /// Read a word at an even address.
    pub fn read_word(&self, addr: u32) -> u16 {
        if let Some(ram) = self.ram_at(addr) {
            let byte = |addr| ram.index(addr).map_or(0xFF, |index| ram.data[index]);
            return u16::from_be_bytes([byte(addr), byte(addr + 1)]);
        }
        if let Some(pads) = self.j_cart.as_ref().filter(|_| JCart::is_here(addr)) {
            let eeprom = self.eeprom.as_ref().and_then(|eeprom| eeprom.read(addr));
            return pads.read() | eeprom.unwrap_or(0) & 0x80;
        }
        if let Some(word) = self.eeprom.as_ref().and_then(|eeprom| eeprom.read(addr)) {
            return word;
        }
        if let Some(svp) = self.svp.as_ref().filter(|_| addr >= SVP_START) {
            return svp.read_main(addr);
        }
        let index = self.rom_index(addr);
        match self.rom.get(index..index + 2) {
            Some(bytes) => u16::from_be_bytes([bytes[0], bytes[1]]),
            None => 0xFFFF,
        }
    }

    /// The processor on the cartridge, if it has one
    pub fn svp_mut(&mut self) -> Option<&mut Svp> {
        self.svp.as_mut()
    }

    pub fn has_svp(&self) -> bool {
        self.svp.is_some()
    }

    /// Let the processor on the cartridge catch up with the master clock.
    pub fn run(&mut self, now: u64) {
        if let Some(svp) = &mut self.svp {
            svp.run(now, &self.rom);
        }
    }

    /// Read a word for the VDP. Through the SVP it comes late, and the game asks
    /// for the next one.
    pub fn read_dma(&self, addr: u32) -> u16 {
        let delay = if self.has_svp() { 2 } else { 0 };
        self.read_word(addr.wrapping_sub(delay) & 0x7F_FFFE)
    }

    /// Sockets for the pads of players 3 and 4, if the cartridge has them
    pub fn j_cart_mut(&mut self) -> Option<&mut JCart> {
        self.j_cart.as_mut()
    }

    pub fn has_j_cart(&self) -> bool {
        self.j_cart.is_some()
    }

    pub fn write_word(&mut self, addr: u32, val: u16) {
        if let Some(pads) = self.j_cart.as_mut().filter(|_| JCart::is_here(addr)) {
            pads.write(val as u8);
        }
        if let Some(eeprom) = &mut self.eeprom {
            eeprom.write_word(addr, val);
        }
        let [high, low] = val.to_be_bytes();
        self.write_ram(addr, high);
        self.write_ram(addr | 1, low);
    }

    pub fn write_byte(&mut self, addr: u32, val: u8) {
        if let Some(pads) = self.j_cart.as_mut().filter(|_| JCart::is_here(addr)) {
            pads.write(val);
        }
        if let Some(eeprom) = &mut self.eeprom {
            eeprom.write_byte(addr, val);
        }
        self.write_ram(addr, val);
    }

    fn write_ram(&mut self, addr: u32, val: u8) {
        if let Some(svp) = &mut self.svp {
            svp.write_main(addr, val);
        }
        if self.is_ram_protected || self.ram_at(addr).is_none() {
            return;
        }
        if let Some(ram) = &mut self.save_ram {
            if let Some(index) = ram.index(addr) {
                ram.is_modified |= ram.data[index] != val;
                ram.data[index] = val;
            }
        }
    }

    /// Write to $A13000 to $A130FF, which is reserved for cartridges.
    pub fn write_register(&mut self, addr: u32, val: u8) {
        match addr & 0xFF {
            0xF1 => {
                self.is_ram_visible = val & 1 != 0
                    || self
                        .save_ram
                        .as_ref()
                        .is_some_and(|ram| ram.start as usize >= self.rom.len());
                self.is_ram_protected = val & 2 != 0;
            }
            // The first bank cannot be switched.
            addr @ (0xF3 | 0xF5 | 0xF7 | 0xF9 | 0xFB | 0xFD | 0xFF) => {
                self.banks[(addr as usize - 0xF1) / 2] = val & 0x3F;
            }
            _ => {}
        }
    }

    // --- Save RAM ---

    pub fn has_save_ram(&self) -> bool {
        self.save_ram
            .as_ref()
            .is_some_and(|ram| ram.is_declared || ram.is_modified)
            || self.eeprom.is_some()
    }

    /// Save files are possible: some cartridges with RAM do not declare it.
    pub fn can_save(&self) -> bool {
        self.save_ram.is_some() || self.eeprom.is_some()
    }

    /// Contents of the save RAM or the EEPROM, if they have changed
    pub fn modified_save(&self) -> Option<&[u8]> {
        if let Some(eeprom) = &self.eeprom {
            return eeprom.modified();
        }
        self.save_ram
            .as_ref()
            .filter(|ram| ram.is_modified)
            .map(|ram| ram.data.as_slice())
    }

    pub fn mark_saved(&mut self) {
        if let Some(ram) = &mut self.save_ram {
            ram.is_modified = false;
        }
        if let Some(eeprom) = &mut self.eeprom {
            eeprom.mark_saved();
        }
    }

    /// Fill the save RAM from a file. An empty one stands for a new file and
    /// changes nothing.
    pub fn load_save(&mut self, data: &[u8]) {
        if let Some(eeprom) = &mut self.eeprom {
            eeprom.load(data);
        }
        let Some(ram) = self.save_ram.as_mut().filter(|_| !data.is_empty()) else {
            return;
        };
        // Some emulators also store the bytes that do not exist.
        let is_padded = ram.lanes != Lanes::Both && data.len() >= ram.data.len() * 2;
        let (step, first) = match (is_padded, ram.lanes) {
            (false, _) => (1, 0),
            (true, Lanes::Odd) => (2, 1),
            (true, _) => (2, 0),
        };
        let bytes = data.iter().skip(first).step_by(step);
        for (target, &byte) in ram.data.iter_mut().zip(bytes) {
            *target = byte;
        }
        ram.is_modified = false;
    }

    // --- Save states ---

    pub fn state(&self) -> CartridgeState {
        CartridgeState {
            banks: self.banks,
            is_ram_visible: self.is_ram_visible,
            is_ram_protected: self.is_ram_protected,
            ram: self
                .save_ram
                .as_ref()
                .map_or_else(Vec::new, |ram| ram.data.clone()),
            eeprom: self.eeprom.as_ref().map(|eeprom| eeprom.chip().clone()),
            j_cart_is_selected: self.j_cart.as_ref().is_some_and(|pads| pads.is_selected),
            svp: self.svp.clone(),
        }
    }

    pub fn set_state(&mut self, state: CartridgeState) {
        self.banks = state.banks;
        self.is_ram_visible = state.is_ram_visible;
        self.is_ram_protected = state.is_ram_protected;
        if let Some(pads) = &mut self.j_cart {
            pads.is_selected = state.j_cart_is_selected;
        }
        if let (Some(eeprom), Some(chip)) = (&mut self.eeprom, state.eeprom) {
            eeprom.set_chip(chip);
        }
        if let (Some(svp), Some(state)) = (&mut self.svp, state.svp) {
            *svp = state;
        }
        if let Some(ram) = &mut self.save_ram {
            if ram.data.len() == state.ram.len() && ram.data != state.ram {
                ram.data = state.ram;
                ram.is_modified = true;
            }
        }
    }
}

/// Undo the format of the Super Magic Drive copier: a header of 512 bytes, and
/// blocks of 16 KB with the odd bytes before the even ones.
fn deinterleave(data: &[u8]) -> Option<Vec<u8>> {
    const HEADER: usize = 512;
    const BLOCK: usize = 0x4000;
    if data.len() % BLOCK != HEADER {
        return None;
    }
    let blocks = &data[HEADER..];
    if data[8] != 0xAA || data[9] != 0xBB {
        // Not this copier. The header may still be there.
        return (blocks.get(0x100..0x104) == Some(b"SEGA".as_slice())).then(|| blocks.to_vec());
    }
    let mut rom = vec![0; blocks.len()];
    for (source, target) in blocks
        .as_chunks::<BLOCK>()
        .0
        .iter()
        .zip(rom.as_chunks_mut::<BLOCK>().0)
    {
        let (odd, even) = source.split_at(BLOCK / 2);
        for (pair, (&even, &odd)) in target
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(even.iter().zip(odd))
        {
            pair.copy_from_slice(&[even, odd]);
        }
    }
    Some(rom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rom(size: usize) -> Vec<u8> {
        let mut rom = vec![0; size];
        for (bank, chunk) in rom.chunks_mut(BANK_SIZE).enumerate() {
            chunk[0] = bank as u8;
        }
        rom
    }

    #[test]
    fn a_file_that_ends_in_the_header_is_no_problem() {
        let mut data = vec![0; 0x1B2];
        data[0x1B0..].copy_from_slice(b"RA");
        for size in 0x1B2..0x1C0 {
            data.resize(size, 0);
            Cartridge::new(&data);
        }
    }

    #[test]
    fn odd_save_ram_from_the_header() {
        let mut data = rom(0x10_0000);
        data[0x1B0..0x1BC].copy_from_slice(b"RA\xF8\x20\x00\x20\x00\x01\x00\x20\x3F\xFF");
        let mut cartridge = Cartridge::new(&data);
        assert!(cartridge.has_save_ram());
        assert!(cartridge.modified_save().is_none());
        cartridge.write_byte(0x20_0001, 0x12);
        cartridge.write_byte(0x20_0002, 0x34);
        assert_eq!(cartridge.read_word(0x20_0000), 0xFF12);
        assert_eq!(cartridge.read_word(0x20_0002), 0xFFFF);
        let save = cartridge.modified_save().unwrap().to_vec();
        assert_eq!((save.len(), save[0]), (0x2000, 0x12));

        let mut other = Cartridge::new(&data);
        other.load_save(&save);
        assert_eq!(other.read_word(0x20_0000), 0xFF12);
        // The same from an emulator that stores all bytes
        let padded: Vec<u8> = save.iter().flat_map(|&byte| [0, byte]).collect();
        other.load_save(&padded);
        assert_eq!(other.read_word(0x20_0000), 0xFF12);
    }

    #[test]
    fn register_switches_between_rom_and_ram() {
        let mut data = rom(0x30_0000);
        data[0x1B0..0x1BC].copy_from_slice(b"RA\xF8\x20\x00\x20\x00\x01\x00\x20\x3F\xFF");
        let mut cartridge = Cartridge::new(&data);
        assert_eq!(cartridge.read_word(0x20_0000), 0x0400);
        cartridge.write_register(0xA130F1, 1);
        cartridge.write_byte(0x20_0001, 0x55);
        assert_eq!(cartridge.read_word(0x20_0000), 0xFF55);
        cartridge.write_register(0xA130F1, 3);
        cartridge.write_byte(0x20_0001, 0x66);
        assert_eq!(cartridge.read_word(0x20_0000), 0xFF55);
        cartridge.write_register(0xA130F1, 0);
        assert_eq!(cartridge.read_word(0x20_0000), 0x0400);
    }

    #[test]
    fn large_roms_have_banks() {
        let mut cartridge = Cartridge::new(&rom(0x50_0000));
        assert_eq!(cartridge.read_word(0x38_0000), 0x0700);
        cartridge.write_register(0xA130FF, 9);
        assert_eq!(cartridge.read_word(0x38_0000), 0x0900);
        cartridge.write_register(0xA130F3, 8);
        assert_eq!(cartridge.read_word(0x08_0000), 0x0800);
        cartridge.reset();
        assert_eq!(cartridge.read_word(0x08_0000), 0x0100);
    }

    #[test]
    fn copier_format_is_undone() {
        let mut data = vec![0; 512 + 0x4000];
        data[8] = 0xAA;
        data[9] = 0xBB;
        data[512..512 + 0x2000].fill(0x22);
        data[512 + 0x2000..].fill(0x11);
        assert_eq!(Cartridge::new(&data).read_word(0x100), 0x1122);
    }

    #[test]
    fn regions() {
        let region = |field: &[u8; 3]| {
            let mut data = rom(0x200);
            data[0x1F0..0x1F3].copy_from_slice(field);
            Cartridge::new(&data).region()
        };
        assert_eq!(region(b"JUE"), Region::Americas);
        assert_eq!(region(b"J  "), Region::Japan);
        assert_eq!(region(b"E  "), Region::Europe);
        assert_eq!(region(b"4  "), Region::Americas);
        assert_eq!(region(b"8  "), Region::Europe);
        assert_eq!(region(b"   "), Region::Americas);
    }
}

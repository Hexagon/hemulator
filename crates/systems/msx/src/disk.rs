//! Disk interface: a ROM with the disk routines, a WD2793 and two drives
//!
//! Each manufacturer connected the controller in its own way, and its ROM knows
//! only that one. There are two that most used, see [`Wiring`].

use crate::bios::{BuiltIn, PAGE};
use emu_core::floppy::{
    boot_sector_geometry, create_floppy, DiskFilesystem, FloppyDrive, FloppyFormat, FloppyGeometry,
};
use emu_core::options::OptionValue;
use emu_core::wd2793::Wd2793;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// Size of the ROM, in page 1
pub const ROM_SIZE: usize = PAGE;

/// Where the registers are
///
/// | | National | Philips, Sony |
/// |---|---|---|
/// | Controller | 7FB8h-7FBBh, also from 7F80h | 7FF8h-7FFBh |
/// | Side | 7FBCh bit 2 | 7FFCh bit 0 |
/// | Drive | 7FBCh bit 0: A, 1: B | 7FFDh bits 0-1: 1 is B, 3 none |
/// | Motor | 7FBCh bit 3 | 7FFDh bit 7 |
/// | INTRQ | 7FBCh bit 7 | 7FFFh bit 6, low |
/// | DRQ | 7FBCh bit 6, low | 7FFFh bit 7, low |
/// | Disk changed | - | 7FFDh bit 2, low |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wiring {
    National,
    Philips,
}

impl OptionValue for Wiring {
    fn choices() -> Vec<Self> {
        vec![Self::National, Self::Philips]
    }

    fn label(self) -> String {
        match self {
            Self::National => "National",
            Self::Philips => "Philips, Sony",
        }
        .into()
    }
}

impl Wiring {
    /// Count the addresses of the registers in the program
    fn detect(rom: &[u8]) -> Self {
        let count = |first: u8| {
            let is_register = |word: &&[u8]| word[1] == 0x7F && word[0] & 0xF8 == first;
            rom.windows(2).filter(is_register).count()
        };
        if count(0xF8) > count(0xB8) {
            Self::Philips
        } else {
            Self::National
        }
    }

    fn register(self, address: u16) -> Option<Register> {
        let offset = address & 0x3FFF;
        let register = (offset & 7) as u8;
        match self {
            Self::National if (0x3F80..0x3FC0).contains(&offset) => Some(match register {
                0..=3 => Register::Controller(register),
                _ => Register::National,
            }),
            Self::Philips if offset >= 0x3FF8 => match register {
                0..=3 => Some(Register::Controller(register)),
                4 => Some(Register::PhilipsSide),
                5 => Some(Register::PhilipsDrive),
                7 => Some(Register::PhilipsLines),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Register {
    Controller(u8),
    National,
    PhilipsSide,
    PhilipsDrive,
    PhilipsLines,
}

/// Interface with its drives
#[derive(Debug, Clone)]
pub struct DiskInterface {
    rom: Cow<'static, [u8]>,
    custom_rom: Option<Vec<u8>>,
    detected_wiring: Wiring,
    /// The choice of the user
    pub chosen_wiring: Option<Wiring>,
    /// Drives that are connected. Without any there is no interface.
    pub drive_count: u8,
    pub drives: [FloppyDrive; 2],
    lines: Lines,
}

/// What a save state has besides the drives
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Lines {
    chip: Wd2793,
    selected: Option<u8>,
    side: u8,
    /// Last value written to select a drive
    control: u8,
}

/// Save state
#[derive(Serialize, Deserialize)]
pub struct State {
    drives: [FloppyDrive; 2],
    lines: Lines,
}

impl Default for DiskInterface {
    fn default() -> Self {
        Self {
            rom: Cow::Borrowed(&[]),
            custom_rom: None,
            detected_wiring: Wiring::National,
            chosen_wiring: None,
            drive_count: 0,
            drives: Default::default(),
            lines: Lines::default(),
        }
    }
}

impl DiskInterface {
    pub fn reset(&mut self) {
        self.lines = Lines::default();
        for drive in &mut self.drives {
            drive.reset();
        }
    }

    /// Use the ROM that belongs to the BIOS, except where the user has mounted another
    pub fn select_rom(&mut self, bios: BuiltIn) {
        self.rom = match (&self.custom_rom, bios) {
            (Some(rom), _) => Cow::Owned(rom.clone()),
            (_, BuiltIn::CBios) => Cow::Borrowed(include_bytes!("../assets/cbios_disk.rom")),
            (_, BuiltIn::Zerobas) => Cow::Borrowed(include_bytes!("../assets/zerobas_disk.rom")),
        };
        self.detected_wiring = Wiring::detect(&self.rom);
    }

    /// Set or remove the ROM of the user. [`Self::select_rom`] makes it active.
    pub fn set_rom(&mut self, rom: Option<Vec<u8>>) {
        self.custom_rom = rom;
    }

    pub fn has_custom_rom(&self) -> bool {
        self.custom_rom.is_some()
    }

    pub fn is_connected(&self) -> bool {
        self.drive_count > 0
    }

    pub fn detected_wiring(&self) -> Wiring {
        self.detected_wiring
    }

    #[inline]
    fn wiring(&self) -> Wiring {
        self.chosen_wiring.unwrap_or(self.detected_wiring)
    }

    /// Whether the address is that of a register, which has to know the time
    pub fn is_register(&self, address: u16) -> bool {
        self.wiring().register(address).is_some()
    }

    /// Let the drives run until a time in ns
    pub fn run(&mut self, now_ns: u64) {
        let (chip, selected) = self.chip();
        chip.run(now_ns, selected);
    }

    fn chip(&mut self) -> (&mut Wd2793, emu_core::wd2793::Selected<'_>) {
        let selected = self.lines.selected.filter(|&n| n < self.drive_count);
        let drive = selected.and_then(|n| self.drives.get_mut(n as usize));
        (&mut self.lines.chip, (drive, self.lines.side))
    }

    /// What the CPU would read, without the effects of reading. The registers of the
    /// controller show what is in the ROM behind them.
    pub fn peek(&self, address: u16) -> u8 {
        match self.wiring().register(address) {
            None | Some(Register::Controller(_)) => {
                let is_rom = address as usize / PAGE == 1;
                let byte = self.rom.get(address as usize % PAGE);
                byte.copied().filter(|_| is_rom).unwrap_or(0xFF)
            }
            Some(Register::National) => {
                self.line(self.lines.chip.interrupt(), 0x80)
                    | self.line(!self.lines.chip.data_request(), 0x40)
                    | 0x3F
            }
            Some(Register::PhilipsSide) => self.lines.side,
            Some(Register::PhilipsDrive) => self.lines.control | 0x04,
            Some(Register::PhilipsLines) => {
                self.line(!self.lines.chip.interrupt(), 0x40)
                    | self.line(!self.lines.chip.data_request(), 0x80)
                    | 0x3F
            }
        }
    }

    fn line(&self, is_high: bool, bit: u8) -> u8 {
        if is_high {
            bit
        } else {
            0
        }
    }

    /// Read, after [`Self::run`] if it is a register
    pub fn read(&mut self, address: u16) -> u8 {
        match self.wiring().register(address) {
            Some(Register::Controller(register)) => {
                let (chip, selected) = self.chip();
                chip.read(register, selected)
            }
            Some(Register::PhilipsDrive) => {
                let is_changed = match self.chip().1 .0 {
                    Some(drive) => drive.take_changed(),
                    None => false,
                };
                self.lines.control & !0x04 | self.line(!is_changed, 0x04)
            }
            _ => self.peek(address),
        }
    }

    pub fn write(&mut self, address: u16, value: u8) {
        match self.wiring().register(address) {
            Some(Register::Controller(register)) => {
                let (chip, selected) = self.chip();
                chip.write(register, value, selected);
            }
            Some(Register::National) => {
                self.lines.side = value >> 2 & 1;
                let selected = [None, Some(0), Some(1), None][value as usize & 3];
                self.select(selected, value & 0x08 != 0);
            }
            Some(Register::PhilipsSide) => self.lines.side = value & 1,
            Some(Register::PhilipsDrive) => {
                self.lines.control = value;
                let selected = [Some(0), Some(1), Some(0), None][value as usize & 3];
                self.select(selected, value & 0x80 != 0);
            }
            _ => {}
        }
    }

    fn select(&mut self, selected: Option<u8>, motor: bool) {
        self.lines.selected = selected;
        for (number, drive) in (0..).zip(&mut self.drives) {
            drive.set_motor(motor && selected == Some(number));
        }
    }

    pub fn state(&self) -> State {
        State {
            drives: self.drives.clone(),
            lines: self.lines.clone(),
        }
    }

    /// Restore a state. The disks stay in the drives.
    pub fn restore(&mut self, state: State) {
        for (drive, mut saved) in self.drives.iter_mut().zip(state.drives) {
            saved.take_disk(drive);
            *drive = saved;
        }
        self.lines = state.lines;
    }
}

/// Tracks of a drive for 3.5 inch disks, and the most that a head reaches
const CYLINDERS: usize = 80;
const MAX_CYLINDERS: usize = 83;
const SECTOR: usize = 512;
const SIDE_SIZE: usize = CYLINDERS * 9 * SECTOR;

/// Prepare the image of a disk: its size tells the format. A short one is filled up.
pub fn load_image(data: &[u8]) -> Option<(Vec<u8>, FloppyGeometry)> {
    let geometry = |cylinders: usize, heads, sectors| FloppyGeometry {
        cylinders: cylinders as u8,
        heads,
        sectors,
    };
    let mut image = data.to_vec();
    // The parameter block is right only if it is about the whole disk
    if let Some(found) = boot_sector_geometry(data) {
        let track = found.heads as usize * found.sectors as usize * SECTOR;
        if found.cylinders as usize * track == data.len() && found.sectors <= 9 {
            return Some((image, found));
        }
    }
    let cylinder = 2 * 9 * SECTOR;
    match data.len() {
        0 => None,
        SIDE_SIZE => Some((image, geometry(CYLINDERS, 1, 9))),
        327_680 => Some((image, geometry(CYLINDERS, 1, 8))),
        655_360 => Some((image, geometry(CYLINDERS, 2, 8))),
        size if size <= 2 * SIDE_SIZE => {
            image.resize(2 * SIDE_SIZE, 0);
            Some((image, geometry(CYLINDERS, 2, 9)))
        }
        size if size <= MAX_CYLINDERS * cylinder => {
            let cylinders = size.div_ceil(cylinder);
            image.resize(cylinders * cylinder, 0);
            Some((image, geometry(cylinders, 2, 9)))
        }
        _ => None,
    }
}

/// An empty, formatted disk with 720 KB
pub fn create_disk(volume_serial: u32) -> Vec<u8> {
    let mut image = create_floppy(FloppyFormat::Floppy720K, DiskFilesystem::Fat, volume_serial);
    // The BIOS calls the program in the boot sector at offset 1Eh: go on with BASIC.
    // For a PC that is a part of the number of hidden sectors that is not used here.
    image[0x1E..0x20].copy_from_slice(&[0xC9, 0x00]); // RET
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiring_of_the_built_in_roms() {
        let mut disk = DiskInterface::default();
        for bios in BuiltIn::choices() {
            disk.select_rom(bios);
            assert_eq!(disk.detected_wiring(), Wiring::National);
            assert_eq!((disk.peek(0x4000), disk.peek(0x4001)), (b'A', b'B'));
        }
        let mut rom = vec![0; ROM_SIZE];
        rom[..3].copy_from_slice(&[0x32, 0xF8, 0x7F]); // LD (7FF8h),A
        disk.set_rom(Some(rom));
        disk.select_rom(BuiltIn::CBios);
        assert_eq!(disk.detected_wiring(), Wiring::Philips);
    }

    /// Restore the head, and wait for the end of the command
    #[test]
    fn both_wirings_reach_the_drives() {
        for (wiring, base, side, drive, value, lines) in [
            (Wiring::National, 0x7FB8, 0x7FBC, 0x7FBC, 0x0D, 0x80),
            (Wiring::Philips, 0x7FF8, 0x7FFC, 0x7FFD, 0x80, 0),
        ] {
            let mut disk = DiskInterface {
                chosen_wiring: Some(wiring),
                drive_count: 1,
                ..DiskInterface::default()
            };
            let (image, geometry) = load_image(&create_disk(1)).unwrap();
            disk.drives[0].insert(image, geometry).unwrap();
            disk.write(side, 1);
            disk.write(drive, value);
            assert!(disk.drives[0].is_turning(), "{wiring:?}");
            disk.drives[0].step(true);
            disk.write(base, 0);
            let status = disk.read(base);
            assert_eq!(status & 0x81, 1, "busy");
            disk.run(20_000_000);
            assert_eq!(disk.drives[0].cylinder(), 0);
            let port = if wiring == Wiring::National {
                0x7FBC
            } else {
                0x7FFF
            };
            let bit = if wiring == Wiring::National {
                0x80
            } else {
                0x40
            };
            assert_eq!(disk.read(port) & bit, lines & bit);
            assert_eq!(disk.read(base) & 0x81, 0);
            if wiring == Wiring::Philips {
                assert_eq!(disk.read(drive), 0x80, "the disk was changed");
                assert_eq!(disk.read(drive), 0x84);
            }
            disk.write(drive, 0x0A);
            assert!(!disk.drives[0].is_turning());
        }
    }

    #[test]
    fn sizes_of_images() {
        let shape = |size: usize| {
            let (image, geometry) = load_image(&vec![0; size])?;
            Some((image.len(), geometry.cylinders, geometry.heads))
        };
        assert_eq!(shape(368_640), Some((368_640, 80, 1)));
        assert_eq!(shape(737_280), Some((737_280, 80, 2)));
        assert_eq!(shape(5000), Some((737_280, 80, 2)));
        assert_eq!(shape(746_496), Some((746_496, 81, 2)));
        assert_eq!(shape(1_474_560), None);
        assert_eq!(shape(0), None);
        let (_, geometry) = load_image(&create_disk(0)).unwrap();
        assert_eq!((geometry.cylinders, geometry.heads), (80, 2));
    }
}

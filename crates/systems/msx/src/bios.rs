//! ROMs of the machine itself
//!
//! Two free ones are built in: C-BIOS, which runs cartridges, and for the MSX
//! zerobas, which adds BASIC to it. The user can mount the ROMs of a real machine
//! instead.

use crate::Model;
use emu_core::options::OptionValue;
use std::borrow::Cow;

/// Where the machine was sold
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Region {
    #[default]
    International,
    Europe,
    Japan,
}

impl OptionValue for Region {
    fn choices() -> Vec<Self> {
        vec![Self::International, Self::Europe, Self::Japan]
    }

    fn label(self) -> String {
        match self {
            Self::International => "International (60 Hz)",
            Self::Europe => "Europe (50 Hz)",
            Self::Japan => "Japan (60 Hz)",
        }
        .into()
    }
}

/// ROMs that are built in
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BuiltIn {
    #[default]
    CBios,
    /// MSX only
    Zerobas,
}

impl OptionValue for BuiltIn {
    fn choices() -> Vec<Self> {
        vec![Self::CBios, Self::Zerobas]
    }

    fn label(self) -> String {
        match self {
            Self::CBios => "C-BIOS",
            Self::Zerobas => "zerobas BASIC",
        }
        .into()
    }
}

/// Size of a page of the address space
pub const PAGE: usize = 0x4000;
/// Size of the main ROM: the BIOS and BASIC
pub const MAIN_SIZE: usize = 0x8000;
/// Size of the second ROM of the MSX2
pub const SUB_SIZE: usize = 0x4000;

/// Byte of the main ROM that tells the character set (bits 0-3), the format of a
/// date (4-6) and the interrupt frequency (7: 50 Hz)
const ID: usize = 0x2B;

pub struct Bios {
    /// From address 0 in slot 0
    pub main: Cow<'static, [u8]>,
    /// C-BIOS has its start screen in the page behind it
    pub logo: &'static [u8],
    /// More of the BIOS in an expanded slot: always on the MSX2, and on the MSX
    /// with zerobas
    pub sub: Cow<'static, [u8]>,
    /// What is in use, unless there is a mounted ROM
    built_in: BuiltIn,
    /// ROMs that the user has mounted
    custom_main: Option<Vec<u8>>,
    custom_sub: Option<Vec<u8>>,
}

impl Bios {
    pub fn new(model: Model, region: Region) -> Self {
        let mut bios = Self {
            main: Cow::Borrowed(&[]),
            logo: &[],
            sub: Cow::Borrowed(&[]),
            built_in: BuiltIn::CBios,
            custom_main: None,
            custom_sub: None,
        };
        bios.select(model, region, BuiltIn::CBios);
        bios
    }

    /// Use the ROMs of a machine, except where the user has mounted others
    pub fn select(&mut self, model: Model, region: Region, built_in: BuiltIn) {
        self.built_in = built_in;
        let c_bios: &[u8] = match (model, region) {
            (Model::Msx, Region::International) => {
                include_bytes!("../assets/cbios_main_msx1.rom")
            }
            (Model::Msx, Region::Europe) => include_bytes!("../assets/cbios_main_msx1_eu.rom"),
            (Model::Msx, Region::Japan) => include_bytes!("../assets/cbios_main_msx1_jp.rom"),
            (Model::Msx2, Region::International) => {
                include_bytes!("../assets/cbios_main_msx2.rom")
            }
            (Model::Msx2, Region::Europe) => include_bytes!("../assets/cbios_main_msx2_eu.rom"),
            (Model::Msx2, Region::Japan) => include_bytes!("../assets/cbios_main_msx2_jp.rom"),
        };
        let has_zerobas = self.has_zerobas();
        self.main = match &self.custom_main {
            Some(custom) => Cow::Owned(custom.clone()),
            None if has_zerobas => zerobas(region),
            None => Cow::Borrowed(c_bios),
        };
        self.logo = match model {
            _ if self.custom_main.is_some() => &[],
            Model::Msx => include_bytes!("../assets/cbios_logo_msx1.rom"),
            Model::Msx2 => include_bytes!("../assets/cbios_logo_msx2.rom"),
        };
        self.sub = match (&self.custom_sub, model) {
            (_, Model::Msx) if has_zerobas => {
                Cow::Borrowed(include_bytes!("../assets/zerobas_sub.rom"))
            }
            (_, Model::Msx) => Cow::Borrowed(&[]),
            (Some(custom), _) => Cow::Owned(custom.clone()),
            (None, _) => Cow::Borrowed(include_bytes!("../assets/cbios_sub_msx2.rom")),
        };
    }

    /// zerobas is in use
    pub fn has_zerobas(&self) -> bool {
        self.built_in == BuiltIn::Zerobas && self.custom_main.is_none()
    }

    /// Set or remove the main ROM of the user. [`Self::select`] makes it active.
    pub fn set_main(&mut self, rom: Option<Vec<u8>>) {
        self.custom_main = rom;
    }

    pub fn set_sub(&mut self, rom: Option<Vec<u8>>) {
        self.custom_sub = rom;
    }

    pub fn has_custom_main(&self) -> bool {
        self.custom_main.is_some()
    }

    pub fn has_custom_sub(&self) -> bool {
        self.custom_sub.is_some()
    }

    /// The machine has a television signal with 50 Hz
    pub fn is_50_hz(&self) -> bool {
        self.main.get(ID).is_some_and(|id| id & 0x80 != 0)
    }
}

/// There is only a European version of zerobas. The others differ in the ID.
fn zerobas(region: Region) -> Cow<'static, [u8]> {
    let rom = include_bytes!("../assets/zerobas_main.rom");
    if region == Region::Europe {
        return Cow::Borrowed(rom);
    }
    let mut rom = rom.to_vec();
    rom[ID] &= !0x80;
    Cow::Owned(rom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_selects_the_rom() {
        for model in [Model::Msx, Model::Msx2] {
            let mut bios = Bios::new(model, Region::International);
            assert_eq!(bios.main.len(), MAIN_SIZE);
            assert!(!bios.is_50_hz());
            bios.select(model, Region::Europe, BuiltIn::CBios);
            assert!(bios.is_50_hz());
            bios.select(model, Region::Japan, BuiltIn::CBios);
            assert!(!bios.is_50_hz());
            assert_eq!(bios.main[ID] & 0x0F, 0);
        }
    }

    #[test]
    fn zerobas_in_all_regions() {
        let mut bios = Bios::new(Model::Msx, Region::International);
        for region in Region::choices() {
            bios.select(Model::Msx, region, BuiltIn::Zerobas);
            assert!(bios.has_zerobas());
            assert_eq!(bios.is_50_hz(), region == Region::Europe);
            assert_eq!(bios.sub.len(), 0x8000);
        }
        bios.set_main(Some(vec![0x55; MAIN_SIZE]));
        bios.select(Model::Msx, Region::Europe, BuiltIn::Zerobas);
        assert!(!bios.has_zerobas());
        assert!(bios.sub.is_empty());
    }

    #[test]
    fn a_mounted_rom_replaces_the_start_screen_too() {
        let mut bios = Bios::new(Model::Msx2, Region::Europe);
        bios.set_main(Some(vec![0x55; MAIN_SIZE]));
        bios.select(Model::Msx2, Region::Europe, BuiltIn::CBios);
        assert_eq!(bios.main[ID], 0x55);
        assert!(bios.logo.is_empty());
        bios.set_main(None);
        bios.select(Model::Msx2, Region::Europe, BuiltIn::CBios);
        assert_eq!(bios.logo.len(), 0x4000);
    }
}

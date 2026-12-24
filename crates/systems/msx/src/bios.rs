//! ROMs of the machine itself
//!
//! C-BIOS is built in. The user can mount the ROMs of a real machine instead,
//! which are needed for BASIC.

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
    /// MSX2 only
    pub sub: Cow<'static, [u8]>,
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
            custom_main: None,
            custom_sub: None,
        };
        bios.select(model, region);
        bios
    }

    /// Use the ROMs of a machine, except where the user has mounted others
    pub fn select(&mut self, model: Model, region: Region) {
        let japan = region == Region::Japan;
        let (main, logo): (&[u8], &[u8]) = match model {
            Model::Msx => (
                if japan {
                    include_bytes!("../assets/cbios_main_msx1_jp.rom")
                } else {
                    include_bytes!("../assets/cbios_main_msx1.rom")
                },
                include_bytes!("../assets/cbios_logo_msx1.rom"),
            ),
            Model::Msx2 => (
                if japan {
                    include_bytes!("../assets/cbios_main_msx2_jp.rom")
                } else {
                    include_bytes!("../assets/cbios_main_msx2.rom")
                },
                include_bytes!("../assets/cbios_logo_msx2.rom"),
            ),
        };
        match &self.custom_main {
            Some(custom) => {
                self.main = Cow::Owned(custom.clone());
                self.logo = &[];
            }
            None => {
                self.main = Cow::Borrowed(main);
                self.logo = logo;
                if region == Region::Europe {
                    make_european(self.main.to_mut(), model);
                }
            }
        }
        self.sub = match (&self.custom_sub, model) {
            (_, Model::Msx) => Cow::Borrowed(&[]),
            (Some(custom), _) => Cow::Owned(custom.clone()),
            (None, _) => Cow::Borrowed(include_bytes!("../assets/cbios_sub.rom")),
        };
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

/// The version of C-BIOS for Europe has another ID and start screen, and for the
/// MSX2 another value for the register with the frequency
fn make_european(rom: &mut [u8], model: Model) {
    rom[ID] = 0xA1;
    match model {
        Model::Msx => rom[0x259D] = b'5',
        Model::Msx2 => {
            rom[0x0FAD] = 0x02;
            rom[0x25B4] = b'5';
        }
    }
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
            bios.select(model, Region::Europe);
            assert!(bios.is_50_hz());
            bios.select(model, Region::Japan);
            assert!(!bios.is_50_hz());
            assert_eq!(bios.main[ID] & 0x0F, 0);
        }
    }

    #[test]
    fn a_mounted_rom_replaces_the_start_screen_too() {
        let mut bios = Bios::new(Model::Msx2, Region::Europe);
        bios.set_main(Some(vec![0x55; MAIN_SIZE]));
        bios.select(Model::Msx2, Region::Europe);
        assert_eq!(bios.main[ID], 0x55);
        assert!(bios.logo.is_empty());
        bios.set_main(None);
        bios.select(Model::Msx2, Region::Europe);
        assert_eq!(bios.logo.len(), 0x4000);
    }
}

//! Memory expansions, which can be used together with most cartridges

use emu_core::mos_8726::Mos8726;
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

/// Which expansion is plugged in, with its size in KB
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExpansionKind {
    #[default]
    None,
    /// Commodore 1700, 1764, 1750 and larger copies
    Reu(usize),
    /// Berkeley Softworks GeoRAM and larger copies
    GeoRam(usize),
}

impl emu_core::options::OptionValue for ExpansionKind {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        self.name()
    }
}

impl ExpansionKind {
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Reu(128),
        Self::Reu(256),
        Self::Reu(512),
        Self::Reu(16384),
        Self::GeoRam(512),
        Self::GeoRam(4096),
    ];

    pub fn name(self) -> String {
        let size = |kb: usize| {
            if kb < 1024 {
                format!("{kb} KB")
            } else {
                format!("{} MB", kb / 1024)
            }
        };
        match self {
            Self::None => "None".into(),
            Self::Reu(kb) => format!("REU {}", size(kb)),
            Self::GeoRam(kb) => format!("GeoRAM {}", size(kb)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Expansion {
    Reu(Box<Mos8726>),
    GeoRam(GeoRam),
}

impl Expansion {
    pub fn new(kind: ExpansionKind) -> Option<Self> {
        match kind {
            ExpansionKind::None => None,
            ExpansionKind::Reu(kb) => Some(Self::Reu(Box::new(Mos8726::new(kb)))),
            ExpansionKind::GeoRam(kb) => Some(Self::GeoRam(GeoRam::new(kb))),
        }
    }

    pub fn kind(&self) -> ExpansionKind {
        match self {
            Self::Reu(unit) => ExpansionKind::Reu(unit.size()),
            Self::GeoRam(unit) => ExpansionKind::GeoRam(unit.ram.len() / 1024),
        }
    }

    pub fn reset(&mut self) {
        match self {
            Self::Reu(unit) => unit.reset(),
            Self::GeoRam(unit) => unit.reset(),
        }
    }

    pub fn irq_line(&self) -> bool {
        matches!(self, Self::Reu(unit) if unit.irq_line())
    }

    /// Whether a transfer by DMA is going on
    #[inline]
    pub fn is_dma_active(&self) -> bool {
        matches!(self, Self::Reu(unit) if unit.is_active())
    }

    /// Value at $DE00-$DFFF, if the expansion answers
    pub fn io_peek(&self, addr: u16) -> Option<u8> {
        match self {
            Self::Reu(unit) if addr >= 0xDF00 && !unit.is_active() => Some(unit.peek(addr as u8)),
            Self::GeoRam(unit) if addr < 0xDF00 => Some(unit.ram[unit.location(addr)]),
            _ => None,
        }
    }

    /// Side effects of a read
    pub fn io_accessed(&mut self, addr: u16) {
        if let Self::Reu(unit) = self {
            if addr >= 0xDF00 && !unit.is_active() {
                unit.read(addr as u8);
            }
        }
    }

    pub fn io_write(&mut self, addr: u16, val: u8) {
        match self {
            Self::Reu(unit) => {
                if addr >= 0xDF00 {
                    unit.write(addr as u8, val);
                }
            }
            Self::GeoRam(unit) => unit.write(addr, val),
        }
    }
}

/// Memory with a window of 256 bytes at $DE00
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoRam {
    #[serde(with = "blob")]
    ram: Vec<u8>,
    /// Page within a block of 16 KB, and the block
    page: u8,
    block: u8,
}

impl GeoRam {
    fn new(kb: usize) -> Self {
        assert!(kb.is_power_of_two(), "unsupported size");
        Self {
            ram: vec![0; kb * 1024],
            page: 0,
            block: 0,
        }
    }

    fn reset(&mut self) {
        self.page = 0;
        self.block = 0;
    }

    fn location(&self, addr: u16) -> usize {
        let at = (self.block as usize) << 14 | (self.page as usize) << 8 | addr as usize & 0xFF;
        at & (self.ram.len() - 1)
    }

    fn write(&mut self, addr: u16, val: u8) {
        match addr {
            0xDE00..=0xDEFF => {
                let at = self.location(addr);
                self.ram[at] = val;
            }
            0xDF80..=0xDFFF if addr & 1 == 0 => self.page = val & 0x3F,
            0xDF80..=0xDFFF => self.block = val,
            _ => {}
        }
    }
}

use super::mmc3_outer::{self, Outer};
use crate::cartridge::{Cartridge, Mirroring};
use crate::ppu::Ppu;
#[cfg(test)]
use emu_core::apu::TimingMode;

/// MMC3 (Mapper 4/TxROM) - Advanced mapper with PRG/CHR banking and scanline IRQ counter
///
/// # Hardware Variants
/// - **MMC3A** (rare, older): IRQ fires when counter == 0, even after reload
/// - **MMC3B** (common): IRQ fires only when counter decrements to 0 (implemented here)
/// - **MMC3C** (common): Same as MMC3B with minor manufacturing differences
///
/// # Hardware Behavior (per NESdev wiki)
/// - **PRG ROM**: Up to 512 KB, four 8KB banks mapped to CPU $8000-$FFFF
/// - **CHR ROM**: Up to 256 KB, eight 1KB banks mapped to PPU $0000-$1FFF
/// - **PRG Banking Modes** (controlled by bit 6 of $8000):
///   * Mode 0: R6 at $8000, R7 at $A000, (-2) at $C000, (-1) at $E000
///   * Mode 1: (-2) at $8000, R7 at $A000, R6 at $C000, (-1) at $E000
///   * (-2) = second-last bank, (-1) = last bank (fixed)
/// - **CHR Banking Modes** (controlled by bit 7 of $8000):
///   * Mode 0: Two 2KB banks at $0000/$0800, four 1KB banks at $1000-$1FFF
///   * Mode 1: Four 1KB banks at $0000-$0FFF, two 2KB banks at $1000/$1800
/// - **Mirroring Control** ($A000 bit 0):
///   * 0 = Vertical mirroring, 1 = Horizontal mirroring
///   * IGNORED if cartridge has 4-screen VRAM (games like Rad Racer 2)
///   * 4-screen VRAM is indicated by iNES header flag and uses 4KB of on-board RAM
/// - **IRQ Counter**: Scanline-based counter triggered by PPU A12 rising edges
///   * $C000: IRQ latch (reload value)
///   * $C001: IRQ reload (clears counter, sets reload flag)
///   * $E000: IRQ disable (also clears pending)
///   * $E001: IRQ enable
///   * Uses "new" MMC3B/C behavior: IRQ fires after counter decrements to 0
///
/// # Implementation Notes
/// - The submapper of NES 2.0 tells the variant:
///   * 0 and 2: MMC3B/C (IRQ on counter decrement to 0)
///   * 1: MMC6, and 4: MMC3A (IRQ when counter == 0, but not when it stays there)
///   * 3: MC-ACC (treated as MMC3C)
/// - Respects 4-screen VRAM from cartridge header, ignoring $A000 when present
/// - This covers F1 Sensation (mapper-controlled H/V) and Rad Racer 2 (4-screen VRAM)
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Mmc3 {
    #[serde(skip)]
    pub(super) prg_rom: Vec<u8>,
    #[serde(skip)]
    pub(super) chr_rom: Vec<u8>,
    bank_select: u8,
    bank_regs: [u8; 8],
    prg_banks: [usize; 4], // four 8KB banks mapped to $8000/$A000/$C000/$E000
    chr_banks: [usize; 8], // eight 1KB banks mapped to $0000-$1FFF
    prg_mode: bool,
    chr_mode: bool,
    irq_latch: u8,
    irq_counter: u8,
    irq_reload: bool,
    irq_enabled: bool,
    irq_pending: bool,
    last_a12: bool,
    /// PRG RAM protection register ($A001)
    /// Bit 7: 1=Enable chip, 0=Disable chip
    /// Bit 6: 0=Allow writes, 1=Deny writes
    /// Default: 0x80 (enabled, writable) to match common emulator behavior
    prg_ram_protect: u8,
    /// Whether the cartridge has 4-screen VRAM (from iNES header)
    /// When true, $A000 mirroring control is ignored (hardware has extra VRAM chips)
    has_four_screen_vram: bool,
    /// MMC3 variant (A, B, or C) - affects IRQ behavior
    /// true = MMC3A (old behavior), false = MMC3B/C (new behavior)
    is_mmc3a: bool,
    #[serde(default)]
    wiring: Wiring,
    /// The game that is chosen on a board with more than one
    #[serde(default)]
    game: u8,
    #[serde(default)]
    outer: Outer,
    /// The pattern RAM of TQROM
    #[serde(default, with = "emu_core::serde_state::blob")]
    chr_ram: Vec<u8>,
}

/// What boards do with the upper bits of the pattern banks
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Wiring {
    #[default]
    Usual,
    /// TKSROM and TLSROM (118): bit 7 chooses the nametable
    Nametables,
    /// TQROM (119): bit 6 chooses RAM
    RomAndRam,
    /// Some banks are RAM: the first of them, and how many (74, 192, 194, 195)
    RamBanks(u16, u8, u8),
    /// Super Mario Bros., Tetris and Nintendo World Cup (37)
    ThreeGames,
    /// Super Spike V'Ball and Nintendo World Cup (47)
    TwoGames,
    /// Other logic takes part: the number of the board
    Outer(u16),
}

/// The bit of a pattern bank that chooses RAM on TQROM
const RAM_BANK: usize = 0x40;

/// Whether a board has this chip
pub fn has_number(number: u16) -> bool {
    matches!(number, 4 | 37 | 47 | 74 | 118 | 119 | 192 | 194 | 195)
        || mmc3_outer::NUMBERS.contains(&number)
}

impl Mmc3 {
    pub fn new(cart: Cartridge, ppu: &mut Ppu) -> Self {
        // Get initial mirroring before moving cart
        let initial_mirroring = cart.get_initial_mirroring();
        // Check if cartridge has 4-screen VRAM (extra VRAM chips on board)
        let has_four_screen = initial_mirroring == Mirroring::FourScreen;

        let has_mmc6 = cart.mapper == 4 && cart.submapper == 1;
        let is_mmc3a =
            has_mmc6 || matches!((cart.mapper, cart.submapper), (4, 4) | (12 | 114 | 182, _));
        let wiring = match cart.mapper {
            118 => Wiring::Nametables,
            119 => Wiring::RomAndRam,
            37 => Wiring::ThreeGames,
            47 => Wiring::TwoGames,
            74 => Wiring::RamBanks(74, 8, 2),
            192 => Wiring::RamBanks(192, 8, 4),
            194 => Wiring::RamBanks(194, 0, 2),
            195 => Wiring::RamBanks(195, 0, 4),
            number if mmc3_outer::NUMBERS.contains(&number) => Wiring::Outer(number),
            _ => Wiring::Usual,
        };
        let mut outer = Outer::default();
        outer.power_on(cart.mapper, cart.submapper);

        let no_chr_rom = cart.chr_rom.is_empty();
        let chr_ram_size = cart.chr_ram_size.unwrap_or(0x2000);

        let mut m = Self {
            prg_rom: cart.prg_rom,
            chr_rom: cart.chr_rom,
            bank_select: 0,
            // The chip starts with anything here. This shows all of 8 KB.
            bank_regs: [0, 2, 4, 5, 6, 7, 0, 1],
            prg_banks: [0; 4],
            chr_banks: [0; 8],
            prg_mode: false,
            chr_mode: false,
            irq_latch: 0,
            irq_counter: 0,
            irq_reload: false,
            irq_enabled: false,
            irq_pending: false,
            last_a12: false,
            // Default to enabled and writable to match common emulator behavior
            // and previous "always on" behavior of NesBus.
            prg_ram_protect: 0x80,
            has_four_screen_vram: has_four_screen,
            is_mmc3a,
            wiring,
            game: 0,
            outer,
            chr_ram: vec![
                0;
                if matches!(wiring, Wiring::RomAndRam | Wiring::RamBanks(..)) || no_chr_rom {
                    chr_ram_size
                } else {
                    0
                }
            ],
        };
        // Use safe initial mirroring (respects header for MMC3)
        ppu.set_mirroring(initial_mirroring);
        m.apply_banks(ppu);
        m
    }

    fn prg_bank_count(&self) -> usize {
        std::cmp::max(1, self.prg_rom.len() / 0x2000)
    }

    fn chr_bank_count(&self) -> usize {
        std::cmp::max(1, self.chr_rom.len() / 0x0400)
    }

    fn apply_banks(&mut self, ppu: &mut Ppu) {
        // PRG banking
        let prg_count = self.prg_bank_count();
        // The banks that a game can choose, and the first of them
        let (game_banks, game_start) = match (self.wiring, self.game) {
            (Wiring::ThreeGames, 0..=2) => (8, 0),
            (Wiring::ThreeGames, 3) => (8, 8),
            (Wiring::ThreeGames, 7) => (8, 0x20),
            (Wiring::ThreeGames, _) => (0x10, 0x10),
            (Wiring::TwoGames, game) => (0x10, 0x10 * game as usize),
            _ => (prg_count, 0),
        };
        let of_game = |bank: usize| (game_start + bank % game_banks) % prg_count;
        let last = of_game(game_banks - 1);
        let second_last = of_game(game_banks.saturating_sub(2));
        let bank6 = of_game(self.bank_regs[6] as usize);
        let bank7 = of_game(self.bank_regs[7] as usize);

        // CRITICAL: PRG bank ordering (DO NOT CHANGE - fixes Super Mario Bros. 3 and other games)
        // The key difference between mode 0 and mode 1 is WHERE the fixed banks appear,
        // while R6 and R7 swap positions between $A000 and $C000.
        //
        // This was verified against:
        // - NESdev wiki MMC3 documentation
        // - Actual testing with Super Mario Bros. 3 (requires correct banking)
        //
        // Common mistake: Swapping R7 with second_last in mode 0, which breaks SMB3!
        if !self.prg_mode {
            // Mode 0: R6 at $8000, R7 at $A000, (-2) at $C000, (-1) at $E000
            // R7 MUST be at $A000, not $C000
            self.prg_banks = [bank6, bank7, second_last, last];
        } else {
            // Mode 1: (-2) at $8000, R7 at $A000, R6 at $C000, (-1) at $E000
            // R7 stays at $A000, R6 moves to $C000
            self.prg_banks = [second_last, bank7, bank6, last];
        }

        if let Wiring::Outer(number) = self.wiring {
            let [bank6, bank7] = [self.bank_regs[6], self.bank_regs[7]].map(usize::from);
            let banks = if self.prg_mode {
                [0xFFFE, bank7, bank6, 0xFFFF]
            } else {
                [bank6, bank7, 0xFFFE, 0xFFFF]
            };
            let banks = self.outer.program(number, banks, self.for_outer());
            self.prg_banks = banks.map(|bank| bank % prg_count);
        }

        self.store_chr_ram(ppu);
        // CHR banking (1KB units with two 2KB registers)
        let [r0, r1, r2, r3, r4, r5, ..] = self.bank_regs.map(usize::from);
        let (r0, r1) = (r0 & !1, r1 & !1);
        self.chr_banks = if self.chr_mode {
            [r2, r3, r4, r5, r0, r0 + 1, r1, r1 + 1]
        } else {
            [r0, r0 + 1, r1, r1 + 1, r2, r3, r4, r5]
        };
        if self.wiring == Wiring::Nametables {
            let tables = &self.chr_banks[..4];
            ppu.set_mirroring(Mirroring::PerTable(std::array::from_fn(|table| {
                (tables[table] >> 7) as u8
            })));
            self.chr_banks = self.chr_banks.map(|bank| bank & 0x7F);
        }
        if let Wiring::ThreeGames | Wiring::TwoGames = self.wiring {
            let is_upper = self.game >= 4 || self.wiring == Wiring::TwoGames && self.game == 1;
            let start = if is_upper { 0x80 } else { 0 };
            self.chr_banks = self.chr_banks.map(|bank| start | bank & 0x7F);
        }
        if let Wiring::Outer(number) = self.wiring {
            let banks = self.chr_banks;
            self.chr_banks = self.outer.patterns(number, banks, self.for_outer());
        }
        let has_ram = matches!(self.wiring, Wiring::RomAndRam | Wiring::RamBanks(..));
        if !has_ram && !self.chr_rom.is_empty() {
            let chr_count = self.chr_bank_count();
            self.chr_banks = self.chr_banks.map(|bank| bank % chr_count);
        }

        self.update_chr_mapping(ppu);
    }

    /// The bank of the pattern RAM that a window shows
    fn chr_ram_bank(&self, window: usize) -> Option<usize> {
        let bank = self.chr_banks[window];
        let ram_bank = match self.wiring {
            Wiring::RomAndRam if bank & RAM_BANK == 0 => None,
            Wiring::RamBanks(_, first, count) => {
                let bank = bank.checked_sub(first as usize);
                bank.filter(|&bank| bank < count as usize)
            }
            _ => Some(bank),
        };
        let has_ram = matches!(self.wiring, Wiring::RomAndRam | Wiring::RamBanks(..));
        let ram_bank = ram_bank.filter(|_| has_ram || self.chr_rom.is_empty());
        ram_bank.map(|bank| bank % (self.chr_ram.len() / 0x400).max(1))
    }

    /// Copy what the game wrote to the pattern RAM of TQROM back from the PPU
    pub(super) fn store_chr_ram(&mut self, ppu: &Ppu) {
        for (window, shown) in ppu.chr.as_chunks::<0x400>().0.iter().take(8).enumerate() {
            if let Some(bank) = self.chr_ram_bank(window) {
                self.chr_ram[bank * 0x400..][..0x400].copy_from_slice(shown);
            }
        }
    }

    pub(super) fn update_chr_mapping(&self, ppu: &mut Ppu) {
        if ppu.chr.len() < 0x2000 {
            ppu.chr.resize(0x2000, 0);
        }

        for (window, shown) in ppu
            .chr
            .as_chunks_mut::<0x400>()
            .0
            .iter_mut()
            .take(8)
            .enumerate()
        {
            let (memory, bank) = match self.chr_ram_bank(window) {
                Some(bank) => (&self.chr_ram, bank),
                None => (
                    &self.chr_rom,
                    self.chr_banks[window] % self.chr_bank_count(),
                ),
            };
            // Out-of-range banks return 0s.
            match memory.get(bank * 0x400..(bank + 1) * 0x400) {
                Some(data) => shown.copy_from_slice(data),
                None => shown.fill(0),
            }
        }
        ppu.set_chr_ram_banks(std::array::from_fn(|window| self.chr_ram_bank(window)));
    }

    pub fn read_prg(&self, addr: u16) -> u8 {
        let bank = ((addr - 0x8000) / 0x2000) as usize;
        let offset = (addr as usize) & 0x1FFF;
        if bank >= self.prg_banks.len() {
            return 0;
        }
        let base = self.prg_banks[bank].saturating_mul(0x2000);
        let idx = base + offset;
        self.prg_rom.get(idx).copied().unwrap_or(0)
    }

    /// What other logic on the board sees of this chip
    fn for_outer(&self) -> mmc3_outer::Chip<'_> {
        mmc3_outer::Chip {
            registers: &self.bank_regs,
            is_swapped: self.chr_mode,
            prg_size: self.prg_rom.len(),
            chr_size: self.chr_rom.len(),
            is_open: self.wram_access().1,
        }
    }

    pub fn press_reset(&mut self, ppu: &mut Ppu) {
        if let Wiring::Outer(number) = self.wiring {
            self.outer.press_reset(number);
            self.apply_banks(ppu);
        }
    }

    /// See [`Outer::ram_mask`]
    pub fn ram_mask(&self) -> u8 {
        match self.wiring {
            Wiring::Outer(number) => self.outer.ram_mask(number),
            _ => 0,
        }
    }

    /// A read below $6000
    pub fn read_register(&self, addr: u16) -> Option<u8> {
        match self.wiring {
            Wiring::Outer(number) => self.outer.read(number, addr),
            _ => None,
        }
    }

    pub fn write_prg(&mut self, addr: u16, val: u8, ppu: &mut Ppu, _cpu_cycles: u64) {
        let Wiring::Outer(number) = self.wiring else {
            self.write_chip(addr, val, ppu);
            return;
        };
        let mut outer = std::mem::take(&mut self.outer);
        let write = outer.write(number, addr, val, self.for_outer());
        self.outer = outer;
        if let Some((addr, val)) = write {
            self.write_chip(addr, val, ppu);
        }
        self.apply_banks(ppu);
    }

    fn write_chip(&mut self, addr: u16, val: u8, ppu: &mut Ppu) {
        match addr {
            0x6000..=0x7FFF if self.wram_access().1 => {
                self.game = match self.wiring {
                    Wiring::ThreeGames => val & 7,
                    Wiring::TwoGames => val & 1,
                    _ => return,
                };
                self.apply_banks(ppu);
            }
            0x8000..=0x9FFF => {
                if addr & 1 == 0 {
                    // Bank select
                    self.bank_select = val & 0x07;
                    self.prg_mode = (val & 0x40) != 0;
                    self.chr_mode = (val & 0x80) != 0;
                    self.apply_banks(ppu);
                } else {
                    // Bank data
                    self.bank_regs[self.bank_select as usize] = val;
                    self.apply_banks(ppu);
                }
            }
            0xA000..=0xBFFF => {
                if addr & 1 == 0 {
                    // Mirroring control: 0=vertical, 1=horizontal
                    // CRITICAL: Only apply if cartridge doesn't have 4-screen VRAM
                    // Games like Rad Racer 2 have extra VRAM chips on the cartridge
                    // and must keep 4-screen mode regardless of $A000 writes
                    if !self.has_four_screen_vram && self.wiring != Wiring::Nametables {
                        let mir = if val & 1 == 0 {
                            Mirroring::Vertical
                        } else {
                            Mirroring::Horizontal
                        };
                        ppu.set_mirroring(mir);
                    }
                } else {
                    // PRG RAM protect ($A001)
                    // Bit 7: 1=Enable chip, 0=Disable chip
                    // Bit 6: 0=Allow writes, 1=Deny writes
                    self.prg_ram_protect = val;
                }
            }
            0xC000..=0xDFFF => {
                if addr & 1 == 0 {
                    self.irq_latch = val;
                } else {
                    // Per MMC3 spec, writing $C001 clears the counter immediately and
                    // requests a reload on the next A12 rising edge.
                    self.irq_counter = 0;
                    self.irq_reload = true;
                }
            }
            0xE000..=0xFFFF => {
                if addr & 1 == 0 {
                    self.irq_enabled = false;
                    self.irq_pending = false; // disabling also clears pending
                } else {
                    self.irq_enabled = true;
                }
            }
            _ => {}
        }
    }

    pub fn notify_a12(&mut self, a12_high: bool) {
        if !self.last_a12 && a12_high {
            // Rising edge clocks the counter per MMC3 spec.
            // When clocked: if counter==0 OR reload flag set, reload from latch; else decrement.
            let reload_flag = self.irq_reload;
            let did_decrement = if self.irq_reload || self.irq_counter == 0 {
                self.irq_counter = self.irq_latch;
                self.irq_reload = false;
                false
            } else {
                self.irq_counter -= 1;
                true
            };

            // Sharp MMC3B/C ("new"): IRQ whenever the counter is 0 after a clock,
            // including every clock when the latch is 0.
            // NEC MMC3A ("old"/alt): only when the counter decremented to 0 or was
            // reloaded because of a $C001 clear.
            if self.irq_counter == 0
                && self.irq_enabled
                && (!self.is_mmc3a || did_decrement || reload_flag)
            {
                self.irq_pending = true;
            }
        }
        self.last_a12 = a12_high;
    }

    pub fn take_irq_pending(&mut self) -> bool {
        self.irq_pending
    }

    pub fn number(&self) -> u16 {
        match self.wiring {
            Wiring::Usual => 4,
            Wiring::Nametables => 118,
            Wiring::RomAndRam => 119,
            Wiring::ThreeGames => 37,
            Wiring::TwoGames => 47,
            Wiring::RamBanks(number, ..) | Wiring::Outer(number) => number,
        }
    }

    pub fn prg_rom(&self) -> &[u8] {
        &self.prg_rom
    }

    pub fn wram_access(&self) -> (bool, bool) {
        // Bit 7: 1=Enable, 0=Disable
        // Bit 6: 0=Write Allow, 1=Write Deny
        let enabled = (self.prg_ram_protect & 0x80) != 0;
        let write_allow = (self.prg_ram_protect & 0x40) == 0;
        (enabled, enabled && write_allow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmc3_prg_banking() {
        let mut prg = vec![0; 0x10000]; // 8 banks of 8KB
        prg[0] = 0x11; // Bank 0
        prg[0x2000] = 0x22; // Bank 1
        prg[0xE000] = 0x88; // Bank 7 (last)

        let cart = Cartridge::new_test(prg, vec![], 4, Mirroring::Horizontal, TimingMode::Ntsc);

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Default: bank6=0, bank7=0, second_last=6, last=7
        // Mode 0: [bank6=0, second_last=6, bank7=0, last=7] at $8000, $A000, $C000, $E000
        assert_eq!(mmc3.read_prg(0x8000), 0x11); // Bank 0
        assert_eq!(mmc3.read_prg(0xE000), 0x88); // Bank 7 (last)

        // Switch bank 6 to 1
        mmc3.write_prg(0x8000, 6, &mut ppu, 0); // Select bank register 6
        mmc3.write_prg(0x8001, 1, &mut ppu, 0); // Set it to 1

        assert_eq!(mmc3.read_prg(0x8000), 0x22); // Now bank 1
    }

    #[test]
    fn boards_with_games_have_an_outer_bank() {
        let numbered =
            |size: usize, bank: usize| -> Vec<u8> { (0..size).map(|i| (i / bank) as u8).collect() };
        let boards: [(u8, u8, [u8; 2], u8); 5] = [
            (37, 0, [1, 7], 3),
            (37, 3, [9, 0xF], 3),
            (37, 4, [0x11, 0x1F], 0x83),
            (47, 0, [1, 0xF], 3),
            (47, 1, [0x11, 0x1F], 0x83),
        ];
        for (number, game, prg, chr) in boards {
            let cart = Cartridge::new_test(
                numbered(0x40000, 0x2000),
                numbered(0x40000, 0x400),
                number,
                Mirroring::Horizontal,
                TimingMode::Ntsc,
            );
            let mut ppu = Ppu::new(vec![0; 0x2000], Mirroring::Horizontal, TimingMode::Ntsc);
            let mut board = Mmc3::new(cart, &mut ppu);
            for (address, value) in [
                (0x6000, game),
                (0x8000, 6),
                (0x8001, 1),
                (0x8000, 2),
                (0x8001, 3),
            ] {
                board.write_prg(address, value, &mut ppu, 0);
            }
            let shown = [0x8000, 0xE000].map(|address| board.read_prg(address));
            assert_eq!(shown, prg, "{number} game {game}");
            assert_eq!(ppu.chr[0x1000], chr, "{number} game {game}");
            assert_eq!(board.number(), number as u16);
        }
    }

    #[test]
    fn some_banks_can_be_ram() {
        for (number, first, count) in [(74, 8, 2), (192, 8, 4), (194, 0, 2), (195, 0, 4)] {
            let cart = Cartridge::new_test(
                vec![0; 0x8000],
                vec![0x11; 0x40000],
                number,
                Mirroring::Horizontal,
                TimingMode::Ntsc,
            );
            let mut ppu = Ppu::new(vec![0; 0x2000], Mirroring::Horizontal, TimingMode::Ntsc);
            let mut board = Mmc3::new(cart, &mut ppu);
            let mut byte_of = |bank: u8| {
                board.write_prg(0x8000, 2, &mut ppu, 0);
                board.write_prg(0x8001, bank, &mut ppu, 0);
                ppu.chr[0x1000]
            };
            assert_eq!(byte_of(first), 0, "{number}");
            assert_eq!(byte_of(first + count - 1), 0, "{number}");
            assert_eq!(byte_of(first + count), 0x11, "{number}");
        }
    }

    /// A board of `mmc3_outer`, with numbered banks
    struct Machine {
        board: Mmc3,
        ppu: Ppu,
    }

    impl Machine {
        fn new(number: u8, submapper: u8, prg_kb: usize, chr_kb: usize) -> Self {
            // The lower and the upper byte of the number begin each bank.
            let numbered = |size_kb: usize, bank: usize| -> Vec<u8> {
                let numbers = (0..size_kb * 0x400 / bank).flat_map(|number| {
                    let mut rom = vec![0; bank];
                    rom[..2].copy_from_slice(&(number as u16).to_le_bytes());
                    rom
                });
                let mut rom: Vec<u8> = numbers.collect();
                rom.resize(size_kb * 0x400, 0);
                rom
            };
            let mut cart = Cartridge::new_test(
                numbered(prg_kb, 0x2000),
                numbered(chr_kb, 0x400),
                number,
                Mirroring::Horizontal,
                TimingMode::Ntsc,
            );
            cart.submapper = submapper;
            let mut ppu = Ppu::new(vec![0; 0x2000], Mirroring::Horizontal, TimingMode::Ntsc);
            let board = Mmc3::new(cart, &mut ppu);
            Self { board, ppu }
        }

        fn write(&mut self, writes: &[(u16, u8)]) {
            for &(address, value) in writes {
                self.board.write_prg(address, value, &mut self.ppu, 0);
            }
        }

        /// Give all registers of MMC3 a value, the patterns first.
        fn write_banks(&mut self, banks: [u8; 8]) {
            for (register, bank) in banks.into_iter().enumerate() {
                self.write(&[(0x8000, register as u8), (0x8001, bank)]);
            }
        }

        fn prg(&self) -> [u16; 4] {
            [0x8000, 0xA000, 0xC000, 0xE000].map(|address| {
                u16::from_le_bytes([address, address + 1].map(|a| self.board.read_prg(a)))
            })
        }

        fn chr(&self) -> [u16; 8] {
            std::array::from_fn(|window| {
                let start = window * 0x400;
                u16::from_le_bytes([self.ppu.chr[start], self.ppu.chr[start + 1]])
            })
        }

        fn press_reset(&mut self) {
            self.board.press_reset(&mut self.ppu);
        }
    }

    /// What MMC3 itself chooses in the tests below
    const BANKS: [u8; 8] = [0xF0, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0x35, 0x3A];

    fn patterns(first: u16) -> [u16; 8] {
        [0, 1, 2, 3, 4, 5, 6, 7].map(|window| first + window)
    }

    #[test]
    fn boards_without_a_choice_are_mmc3() {
        // The last banks are right also if the size is no power of two.
        for number in [12, 114, 115, 121, 182, 187, 248, 254] {
            let mut machine = Machine::new(number, 0, 96, 256);
            assert_eq!(machine.prg(), [0, 1, 10, 11], "{number}");
            assert_eq!(machine.board.number(), number as u16);
            machine.press_reset();
            assert_eq!(machine.prg(), [0, 1, 10, 11], "{number}");
        }
    }

    #[test]
    fn mapper_12_has_a_line_for_each_half_of_the_patterns() {
        let mut machine = Machine::new(12, 0, 256, 512);
        machine.write_banks(BANKS);
        for (value, left, right) in [(0x01, 1, 0), (0x10, 0, 1), (0x11, 1, 1), (0xEE, 0, 0)] {
            machine.write(&[(0x4132, value), (0x4032, 0xFF), (0x6100, 0xFF)]);
            let mut expected = patterns(0xF0);
            expected[..4].iter_mut().for_each(|bank| *bank += left << 8);
            expected[4..]
                .iter_mut()
                .for_each(|bank| *bank += right << 8);
            assert_eq!(machine.chr(), expected, "{value:02X}");
        }
        assert_eq!(machine.board.read_register(0x4132), Some(1));
        assert_eq!(machine.board.read_register(0x4032), None);
        assert!(machine.board.is_mmc3a);
    }

    #[test]
    fn mapper_44_has_seven_blocks() {
        let mut machine = Machine::new(44, 0, 1024, 1024);
        machine.write_banks(BANKS);
        assert_eq!(machine.prg(), [5, 10, 14, 15]);
        machine.write(&[(0xA001, 0x83)]);
        assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
        assert_eq!(machine.chr(), patterns(0x1F0));
        assert!(machine.board.wram_access().1);
        // The last one is twice as large, and has two numbers.
        for value in [6, 7] {
            machine.write(&[(0xA001, value)]);
            assert_eq!(machine.prg(), [0x75, 0x7A, 0x7E, 0x7F]);
            assert_eq!(machine.chr(), patterns(0x3F0));
        }
        machine.press_reset();
        assert_eq!(machine.prg(), [5, 10, 14, 15]);
    }

    #[test]
    fn mapper_45_has_four_registers_and_a_lock() {
        let mut machine = Machine::new(45, 0, 4096, 4096);
        machine.write_banks(BANKS);
        assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
        assert_eq!(machine.chr(), patterns(0xF0));
        // 128 KB of each, from bank $D0 of the program and $580 of the patterns
        for value in [0x80, 0xD0, 0x5E, 0x30] {
            machine.write(&[(0x6000, value)]);
        }
        assert_eq!(machine.prg(), [0x1D5, 0x1DA, 0x1DE, 0x1DF]);
        assert_eq!(machine.chr(), patterns(0x5F0));
        // Only 1 KB of patterns: all windows are the same.
        for value in [0x12, 0x20, 0x17, 0x70] {
            machine.write(&[(0x6000, value)]);
        }
        assert_eq!(machine.prg(), [0x25, 0x2A, 0x2E, 0x2F]);
        assert_eq!(machine.chr(), [0x112; 8]);
        // Now they are locked, until $6001 or the button.
        for reset in [true, false] {
            for value in [0, 0x40, 0x0F, 0x30] {
                machine.write(&[(0x6000, value)]);
            }
            assert_eq!(machine.prg(), [0x25, 0x2A, 0x2E, 0x2F]);
            if reset {
                machine.press_reset();
            } else {
                machine.write(&[(0x6001, 0)]);
            }
            assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
            for value in [0x12, 0x20, 0x17, 0x70] {
                machine.write(&[(0x6000, value)]);
            }
        }
        let switch = [0x5010, 0x5020, 0x5800].map(|a| machine.board.read_register(a));
        assert_eq!(switch, [Some(1), Some(0), Some(0)]);
    }

    #[test]
    fn mapper_49_begins_with_32_kb() {
        let mut machine = Machine::new(49, 0, 512, 512);
        machine.write_banks(BANKS);
        assert_eq!(machine.prg(), [0, 1, 2, 3]);
        assert_eq!(machine.chr(), patterns(0x70));
        machine.write(&[(0x6000, 0xA0)]);
        assert_eq!(machine.prg(), [0x28, 0x29, 0x2A, 0x2B]);
        assert_eq!(machine.chr(), patterns(0x170));
        machine.write(&[(0x6000, 0xF1)]);
        assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
        // The register is closed with the RAM.
        machine.write(&[(0xA001, 0xC0), (0x6000, 0), (0xA001, 0), (0x6000, 0)]);
        assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
        machine.press_reset();
        assert_eq!(machine.prg(), [0, 1, 2, 3]);
    }

    #[test]
    fn mapper_52_has_blocks_of_two_sizes_and_a_lock() {
        let mut machine = Machine::new(52, 0, 1024, 1024);
        machine.write_banks(BANKS);
        assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
        assert_eq!(machine.chr(), patterns(0xF0));
        machine.write(&[(0xA001, 0), (0x6000, 0x0F), (0xA001, 0x80)]);
        assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
        // Large blocks do not use the lowest bit.
        machine.write(&[(0x6000, 0x33)]);
        assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
        assert_eq!(machine.chr(), patterns(0x1F0));
        machine.write(&[(0x6000, 0x5D)]);
        assert_eq!(machine.prg(), [0x55, 0x5A, 0x5E, 0x5F]);
        assert_eq!(machine.chr(), patterns(0x2F0));
        machine.write(&[(0x6000, 0xEE), (0x6000, 0)]);
        assert_eq!(machine.prg(), [0x65, 0x6A, 0x6E, 0x6F]);
        assert_eq!(machine.chr(), patterns(0x370));
        machine.press_reset();
        assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
        machine.write(&[(0x6000, 0x08)]);
        assert_eq!(machine.prg(), [5, 10, 14, 15]);
    }

    #[test]
    fn supergame_boards_have_their_registers_in_another_order() {
        // The address and the number of each register, in the order of MMC3
        type Order = ([u16; 8], [u8; 8]);
        const FIRST: Order = (
            [
                0xA000, 0xC000, 0x8001, 0x8000, 0xA001, 0xC001, 0xE000, 0xE001,
            ],
            [0, 2, 6, 1, 7, 3, 4, 5],
        );
        const SECOND: Order = (
            [
                0xA000, 0x8001, 0xC000, 0x8000, 0xC001, 0xA001, 0xE000, 0xE001,
            ],
            [0, 5, 1, 3, 7, 2, 4, 6],
        );
        for (number, submapper, (addresses, numbers)) in
            [(114, 0, FIRST), (182, 0, FIRST), (114, 1, SECOND)]
        {
            let mut machine = Machine::new(number, submapper, 256, 512);
            let [select, data, mirroring, protect, latch, reload, off, on] = addresses;
            for (number, bank) in numbers.into_iter().zip(BANKS) {
                machine.write(&[(select, number), (data, bank)]);
            }
            assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
            assert_eq!(machine.chr(), patterns(0xF0));
            machine.write(&[(select, 0xC0), (mirroring, 0), (protect, 0)]);
            assert_eq!(machine.prg(), [0x1E, 0x1A, 0x15, 0x1F]);
            assert_eq!(machine.chr()[4..], [0xF0, 0xF1, 0xF2, 0xF3]);
            assert_eq!(machine.ppu.get_mirroring(), Mirroring::Vertical);
            assert!(!machine.board.wram_access().0);
            // These work although the RAM is off.
            machine.write(&[(0x6000, 0x87), (0x6001, 1)]);
            assert_eq!(machine.prg(), [14, 15, 14, 15]);
            assert_eq!(machine.chr()[4], 0x1F0);
            machine.write(&[(0x6000, 0xA7)]);
            assert_eq!(machine.prg(), [12, 13, 14, 15]);

            machine.write(&[(latch, 1), (reload, 0), (on, 0)]);
            for has_irq in [false, true] {
                machine.board.notify_a12(false);
                machine.board.notify_a12(true);
                assert_eq!(machine.board.take_irq_pending(), has_irq);
            }
            machine.write(&[(off, 0)]);
            assert!(!machine.board.take_irq_pending());
        }
    }

    #[test]
    fn mapper_115_can_be_nrom() {
        for number in [115, 248] {
            let mut machine = Machine::new(number, 0, 512, 512);
            machine.write_banks(BANKS);
            assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
            machine.write(&[(0xA001, 0), (0x6000, 0x85), (0x6002, 0xFF)]);
            assert_eq!(machine.prg(), [10, 11, 10, 11]);
            assert_eq!(machine.chr(), patterns(0xF0));
            machine.write(&[(0x6000, 0xE5), (0x6001, 1)]);
            assert_eq!(machine.prg(), [0x28, 0x29, 0x2A, 0x2B]);
            assert_eq!(machine.chr(), patterns(0x1F0));
            machine.write(&[(0x6000, 0x40)]);
            assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
            assert!(!machine.board.is_mmc3a);
        }
    }

    #[test]
    fn mapper_121_answers_and_has_hidden_banks() {
        let mut machine = Machine::new(121, 0, 256, 512);
        machine.write_banks(BANKS);
        let mut expected = patterns(0xF0);
        expected[4..].iter_mut().for_each(|bank| *bank += 0x100);
        assert_eq!(machine.chr(), expected);
        let answers = [0, 1, 2, 3].map(|index| {
            machine.write(&[(0x5000, index)]);
            machine.board.read_register(0x5ABC)
        });
        assert_eq!(answers, [Some(0x83), Some(0x83), Some(0x42), Some(0)]);

        // The bits are in the opposite order: $28 is bank 5, $18 is 6, $38 is 7. The first
        // is chosen before the command, and the others after it. MMC3 gets the writes too.
        machine.write(&[(0x8001, 0x28), (0x8003, 0x26)]);
        assert_eq!(machine.prg()[1..], [8, 0x1E, 5]);
        machine.write(&[(0x8003, 0x28), (0x8001, 0x18)]);
        assert_eq!(machine.prg()[1..], [8, 6, 5]);
        machine.write(&[(0x8003, 0x2A), (0x8001, 0x38)]);
        assert_eq!(machine.prg()[1..], [7, 6, 5]);
        machine.write(&[(0x8003, 0x2F), (0x8001, 0x04)]);
        assert_eq!(machine.prg()[1..], [7, 6, 5]);
        machine.write(&[(0x8003, 0x20), (0x8001, 0)]);
        assert_eq!(machine.prg()[1..], [7, 6, 8]);
        machine.write(&[(0x8003, 0x2C)]);
        assert_eq!(machine.prg()[1..], [7, 6, 8]);
        machine.write(&[(0x8001, 0x20), (0x8003, 0x2C)]);
        assert_eq!(machine.prg()[1..], [7, 6, 1]);
        machine.write(&[(0x8003, 0x00)]);
        assert_eq!(machine.prg()[1..], [4, 0x1E, 0x1F]);

        let mut machine = Machine::new(121, 0, 512, 512);
        machine.write_banks(BANKS);
        assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
        machine.write(&[(0x5180, 0x80)]);
        assert_eq!(machine.prg(), [0x35, 0x3A, 0x3E, 0x3F]);
        assert_eq!(machine.chr(), patterns(0x1F0));
        machine.press_reset();
        assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
    }

    #[test]
    fn mapper_187_can_be_nrom() {
        let mut machine = Machine::new(187, 0, 256, 512);
        machine.write_banks(BANKS);
        let mut expected = patterns(0xF0);
        expected[4..].iter_mut().for_each(|bank| *bank += 0x100);
        assert_eq!(machine.chr(), expected);
        machine.write(&[(0x5001, 0x80)]);
        assert_eq!(machine.prg(), [0x15, 0x1A, 0x1E, 0x1F]);
        machine.write(&[(0x5000, 0x8F)]);
        assert_eq!(machine.prg(), [14, 15, 14, 15]);
        machine.write(&[(0x5000, 0xAE)]);
        assert_eq!(machine.prg(), [12, 13, 14, 15]);
        assert_eq!(machine.board.read_register(0x5000).unwrap() & 0x80, 0x80);
    }

    #[test]
    fn mapper_189_chooses_the_program_in_32_kb() {
        let mut machine = Machine::new(189, 0, 256, 256);
        machine.write_banks(BANKS);
        assert_eq!(machine.prg(), [0, 1, 2, 3]);
        assert_eq!(machine.chr(), patterns(0xF0));
        for (address, value) in [(0x4132, 0x30), (0x6000, 0x03), (0x7003, 0x33)] {
            machine.write(&[(0x4020, 0), (address, value)]);
            assert_eq!(machine.prg(), [12, 13, 14, 15]);
        }
    }

    #[test]
    fn mapper_205_has_four_blocks() {
        let mut machine = Machine::new(205, 0, 512, 512);
        machine.write_banks(BANKS);
        for (game, prg, chr) in [
            (0, [0x15, 0x1A, 0x1E, 0x1F], 0xF0),
            (1, [0x15, 0x1A, 0x1E, 0x1F], 0xF0),
            (2, [0x25, 0x2A, 0x2E, 0x2F], 0x170),
            (3, [0x35, 0x3A, 0x3E, 0x3F], 0x1F0),
        ] {
            machine.write(&[(0x6000, game)]);
            assert_eq!(machine.prg(), prg, "game {game}");
            assert_eq!(machine.chr(), patterns(chr), "game {game}");
        }
        machine.write(&[(0x6000, 1), (0x8000, 6), (0x8001, 5)]);
        assert_eq!(machine.prg()[0], 0x15);
        machine.press_reset();
        assert_eq!(machine.prg()[0], 5);
    }

    #[test]
    fn mapper_245_chooses_half_of_the_program_with_the_patterns() {
        let mut machine = Machine::new(245, 0, 1024, 0);
        machine.ppu.chr[0x1C00] = 0x77;
        machine.write_banks([2, 2, 0, 0, 0, 0, 5, 6]);
        assert_eq!(machine.prg(), [0x45, 0x46, 0x7E, 0x7F]);
        // With the halves of the patterns exchanged, other registers count.
        machine.write(&[(0x8000, 0x80)]);
        assert_eq!(machine.prg(), [5, 6, 0x3E, 0x3F]);
        machine.write(&[(0x8000, 0x82), (0x8001, 0xFF)]);
        assert_eq!(machine.prg(), [0x45, 0x46, 0x7E, 0x7F]);
        // The RAM has no banks.
        assert_eq!(machine.ppu.chr[0x1C00], 0x77);
        assert_eq!(machine.board.chr_banks, [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn mapper_254_inverts_its_ram_at_first() {
        let mut machine = Machine::new(254, 0, 128, 128);
        assert_eq!(machine.board.ram_mask(), 0);
        machine.write(&[(0xA001, 0xA5), (0xA000, 0), (0x8001, 0)]);
        assert_eq!(machine.board.ram_mask(), 0xA5);
        machine.write(&[(0x8000, 0)]);
        assert_eq!(machine.board.ram_mask(), 0);
        machine.write(&[(0xA001, 0x5A)]);
        assert_eq!(machine.board.ram_mask(), 0);
        machine.press_reset();
        machine.write(&[(0xA001, 0x5A)]);
        assert_eq!(machine.board.ram_mask(), 0x5A);
    }

    /// Whatever a program does, with ROMs of any size, nothing panics, and a state goes on
    /// as the machine that it was taken from.
    #[test]
    fn outer_boards_stand_any_program() {
        let sizes = [(0, 0), (4, 1), (8, 0), (24, 3), (128, 40), (1024, 512)];
        for number in mmc3_outer::NUMBERS {
            for (submapper, (prg, chr)) in (0..2).flat_map(|s| sizes.map(|size| (s, size))) {
                let mut machine = Machine::new(number as u8, submapper, prg, chr);
                let mut restored: Option<Machine> = None;
                let mut random = 1u32;
                for step in 0..400 {
                    random = random.wrapping_mul(0x41C6_4E6D).wrapping_add(0x3039);
                    let (address, value) = ((random >> 12) as u16 | 0x4020, (random >> 24) as u8);
                    let act = |machine: &mut Machine| {
                        machine.write(&[(address, value)]);
                        machine.board.notify_a12(value & 1 != 0);
                        if value == 7 {
                            machine.press_reset();
                        }
                        (
                            (machine.prg(), machine.chr(), machine.board.ram_mask()),
                            machine.board.read_register(address & 0x1FFF | 0x4000),
                            machine.board.take_irq_pending(),
                        )
                    };
                    let seen = act(&mut machine);
                    if let Some(restored) = &mut restored {
                        assert_eq!(act(restored), seen, "{number}.{submapper} at {step}");
                    }
                    if step == 200 {
                        machine.board.store_chr_ram(&machine.ppu);
                        let state = serde_json::to_string(&machine.board).unwrap();
                        let mut other = Machine::new(number as u8, submapper, prg, chr);
                        let mut board: Mmc3 = serde_json::from_str(&state).unwrap();
                        board.prg_rom = std::mem::take(&mut other.board.prg_rom);
                        board.chr_rom = std::mem::take(&mut other.board.chr_rom);
                        board.update_chr_mapping(&mut other.ppu);
                        other.board = board;
                        restored = Some(other);
                    }
                }
            }
        }
    }

    #[test]
    fn mmc3_irq_counter() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set IRQ latch to 2
        mmc3.write_prg(0xC000, 2, &mut ppu, 0);
        // Reload counter (sets flag, actual reload happens on next A12 edge)
        mmc3.write_prg(0xC001, 0, &mut ppu, 0);
        // Enable IRQ
        mmc3.write_prg(0xE001, 0, &mut ppu, 0);

        // Counter hasn't been reloaded yet (no A12 edge)
        assert_eq!(mmc3.irq_counter, 0);
        assert!(!mmc3.irq_pending);

        // Simulate A12 rising edges (PPU fetches)
        mmc3.notify_a12(false);
        mmc3.notify_a12(true); // Counter reloaded to 2 because irq_reload was set
        assert_eq!(mmc3.irq_counter, 2);

        mmc3.notify_a12(false);
        mmc3.notify_a12(true); // Counter decrements to 1
        assert_eq!(mmc3.irq_counter, 1);

        mmc3.notify_a12(false);
        mmc3.notify_a12(true); // Counter decrements to 0, IRQ fires
        assert_eq!(mmc3.irq_counter, 0);
        assert!(mmc3.irq_pending);
    }

    #[test]
    fn mmc3_mirroring_control() {
        let cart = Cartridge::new_test(
            vec![0; 0x4000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Switch to vertical mirroring
        mmc3.write_prg(0xA000, 0, &mut ppu, 0);
        // PPU should now have vertical mirroring set
        // (We can't directly test this without accessing ppu.mirroring)

        // Switch to horizontal mirroring
        mmc3.write_prg(0xA000, 1, &mut ppu, 0);
    }

    #[test]
    fn mmc3_irq_zero_latch() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set IRQ latch to 0
        mmc3.write_prg(0xC000, 0, &mut ppu, 0);
        // Reload counter
        mmc3.write_prg(0xC001, 0, &mut ppu, 0);
        // Enable IRQ
        mmc3.write_prg(0xE001, 0, &mut ppu, 0);

        // First A12 edge should reload counter to 0
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);

        // Sharp MMC3 (default): the counter is 0 after the clock, so IRQ fires
        // on every clock while the latch is 0 (blargg mmc3_test_2/5-MMC3).
        assert!(
            mmc3.take_irq_pending(),
            "IRQ fires when reloading to 0 (Sharp MMC3)"
        );
    }

    #[test]
    fn mmc3_irq_decrement_from_1_to_0() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set IRQ latch to 1
        mmc3.write_prg(0xC000, 1, &mut ppu, 0);
        // Reload counter
        mmc3.write_prg(0xC001, 0, &mut ppu, 0);
        // Enable IRQ
        mmc3.write_prg(0xE001, 0, &mut ppu, 0);

        // First A12 edge: reload counter to 1
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(!mmc3.take_irq_pending(), "No IRQ when reloading to 1");

        // Second A12 edge: decrement from 1 to 0, should fire IRQ
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(
            mmc3.take_irq_pending(),
            "IRQ should fire when decrementing to 0"
        );
    }

    #[test]
    fn mmc3_irq_latch_value_1_cycle() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set IRQ latch to 1
        mmc3.write_prg(0xC000, 1, &mut ppu, 0);
        // Reload counter
        mmc3.write_prg(0xC001, 0, &mut ppu, 0);
        // Enable IRQ
        mmc3.write_prg(0xE001, 0, &mut ppu, 0);

        // First A12 edge: reload to 1
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(!mmc3.take_irq_pending());

        // Second A12 edge: decrement to 0, fires IRQ
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(mmc3.take_irq_pending());

        // Acknowledge IRQ (disable then enable)
        mmc3.write_prg(0xE000, 0, &mut ppu, 0);
        mmc3.write_prg(0xE001, 0, &mut ppu, 0);

        // Third A12 edge: counter is 0, reload to 1
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(!mmc3.take_irq_pending());

        // Fourth A12 edge: decrement to 0 again, fires IRQ
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(mmc3.take_irq_pending());
    }

    // ============================================================================
    // MMC3 Edge Case Tests
    // ============================================================================

    #[test]
    fn mmc3_chr_bank_r0_r1_even_alignment() {
        // R0 and R1 are 2KB banks, so bit 0 should be masked to ensure even alignment
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0x11; 0x10000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set R0 to an odd value - should be masked to even
        mmc3.write_prg(0x8000, 0, &mut ppu, 0); // Select R0
        mmc3.write_prg(0x8001, 0x05, &mut ppu, 0); // Try to set to 5 (odd)

        // R0 should actually be 4 (0x05 & 0xFE = 0x04)
        assert_eq!(
            mmc3.bank_regs[0], 0x05,
            "Bank register stores original value"
        );
        // But the actual bank used should be even
        let expected_bank = 0x05 & 0xFE; // Masked and wrapped
        assert_eq!(mmc3.chr_banks[0], expected_bank);
        assert_eq!(mmc3.chr_banks[1], expected_bank + 1);

        // Set R1 to an odd value
        mmc3.write_prg(0x8000, 1, &mut ppu, 0); // Select R1
        mmc3.write_prg(0x8001, 0x07, &mut ppu, 0); // Try to set to 7 (odd)

        let expected_bank = 0x07 & 0xFE;
        assert_eq!(mmc3.chr_banks[2], expected_bank);
        assert_eq!(mmc3.chr_banks[3], expected_bank + 1);
    }

    #[test]
    fn mmc3_chr_bank_overflow() {
        // Test that CHR banks wrap correctly when r0+1 or r1+1 would exceed bank count
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set R0 to 6 (even) - R0+1 would be 7, which is the last valid bank
        mmc3.write_prg(0x8000, 0, &mut ppu, 0);
        mmc3.write_prg(0x8001, 6, &mut ppu, 0);

        // Banks 0 and 1 should be 6 and 7
        assert_eq!(mmc3.chr_banks[0], 6);
        assert_eq!(mmc3.chr_banks[1], 7);

        // Set R0 to 8 (which wraps to 0 after modulo)
        mmc3.write_prg(0x8001, 8, &mut ppu, 0);
        assert_eq!(mmc3.chr_banks[0], 0); // 8 % 8 = 0
        assert_eq!(mmc3.chr_banks[1], 1); // (8 % 8) + 1 = 1
    }

    #[test]
    fn mmc3_prg_mode_switching() {
        let mut prg = vec![0; 0x10000]; // 8 banks of 8KB
        for i in 0..8 {
            prg[i * 0x2000] = (0x11 * (i + 1)) as u8; // Distinctive byte at start of each bank
        }

        let cart = Cartridge::new_test(prg, vec![], 4, Mirroring::Horizontal, TimingMode::Ntsc);

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set R6 to bank 1, R7 to bank 2
        mmc3.write_prg(0x8000, 6, &mut ppu, 0);
        mmc3.write_prg(0x8001, 1, &mut ppu, 0);
        mmc3.write_prg(0x8000, 7, &mut ppu, 0);
        mmc3.write_prg(0x8001, 2, &mut ppu, 0);

        // Mode 0: R6 at $8000, R7 at $A000, (-2) at $C000, (-1) at $E000
        assert_eq!(mmc3.read_prg(0x8000), 0x22); // Bank 1 (R6)
        assert_eq!(mmc3.read_prg(0xA000), 0x33); // Bank 2 (R7)
        assert_eq!(mmc3.read_prg(0xC000), 0x77); // Bank 6 (second last)
        assert_eq!(mmc3.read_prg(0xE000), 0x88); // Bank 7 (last)

        // Switch to mode 1 by setting bit 6 of bank select
        mmc3.write_prg(0x8000, 0x40, &mut ppu, 0);

        // Mode 1: (-2) at $8000, R7 at $A000, R6 at $C000, (-1) at $E000
        assert_eq!(mmc3.read_prg(0x8000), 0x77); // Bank 6 (second last)
        assert_eq!(mmc3.read_prg(0xA000), 0x33); // Bank 2 (R7)
        assert_eq!(mmc3.read_prg(0xC000), 0x22); // Bank 1 (R6)
        assert_eq!(mmc3.read_prg(0xE000), 0x88); // Bank 7 (last)
    }

    #[test]
    fn mmc3_chr_mode_switching() {
        let mut chr = vec![0; 0x4000]; // 16 1KB banks
        for i in 0..16 {
            chr[i * 0x0400] = (0x10 + i) as u8;
        }

        let cart = Cartridge::new_test(
            vec![0; 0x4000],
            chr,
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set bank registers
        mmc3.write_prg(0x8000, 0, &mut ppu, 0);
        mmc3.write_prg(0x8001, 0, &mut ppu, 0); // R0 = 0 (banks 0-1)
        mmc3.write_prg(0x8000, 1, &mut ppu, 0);
        mmc3.write_prg(0x8001, 2, &mut ppu, 0); // R1 = 2 (banks 2-3)
        mmc3.write_prg(0x8000, 2, &mut ppu, 0);
        mmc3.write_prg(0x8001, 4, &mut ppu, 0); // R2 = 4
        mmc3.write_prg(0x8000, 3, &mut ppu, 0);
        mmc3.write_prg(0x8001, 5, &mut ppu, 0); // R3 = 5
        mmc3.write_prg(0x8000, 4, &mut ppu, 0);
        mmc3.write_prg(0x8001, 6, &mut ppu, 0); // R4 = 6
        mmc3.write_prg(0x8000, 5, &mut ppu, 0);
        mmc3.write_prg(0x8001, 7, &mut ppu, 0); // R5 = 7

        // Mode 0: [R0, R0+1, R1, R1+1, R2, R3, R4, R5]
        assert_eq!(mmc3.chr_banks, [0, 1, 2, 3, 4, 5, 6, 7]);

        // Switch to mode 1 by setting bit 7
        mmc3.write_prg(0x8000, 0x80, &mut ppu, 0);

        // Mode 1: [R2, R3, R4, R5, R0, R0+1, R1, R1+1]
        assert_eq!(mmc3.chr_banks, [4, 5, 6, 7, 0, 1, 2, 3]);
    }

    #[test]
    fn mmc3_irq_disabled_then_reenabled() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set IRQ latch and reload
        mmc3.write_prg(0xC000, 1, &mut ppu, 0);
        mmc3.write_prg(0xC001, 0, &mut ppu, 0);
        mmc3.write_prg(0xE001, 0, &mut ppu, 0); // Enable IRQ

        // Clock to reload
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert_eq!(mmc3.irq_counter, 1);

        // Clock to 0 - should fire
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(mmc3.take_irq_pending());

        // Disable IRQ
        mmc3.write_prg(0xE000, 0, &mut ppu, 0);
        assert!(!mmc3.irq_enabled);
        assert!(!mmc3.irq_pending, "Disabling IRQ should clear pending flag");

        // Clock again - no IRQ should fire
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(!mmc3.take_irq_pending());

        // Re-enable IRQ
        mmc3.write_prg(0xE001, 0, &mut ppu, 0);

        // Counter is now 1, clock to 0 should fire again
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert!(mmc3.take_irq_pending());
    }

    #[test]
    fn mmc3_multiple_consecutive_a12_edges() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set IRQ latch to 3
        mmc3.write_prg(0xC000, 3, &mut ppu, 0);
        mmc3.write_prg(0xC001, 0, &mut ppu, 0);
        mmc3.write_prg(0xE001, 0, &mut ppu, 0);

        // Only rising edges should clock the counter
        mmc3.notify_a12(false);
        mmc3.notify_a12(true); // Edge 1: reload to 3
        assert_eq!(mmc3.irq_counter, 3);

        // Multiple high states shouldn't clock
        mmc3.notify_a12(true);
        mmc3.notify_a12(true);
        assert_eq!(mmc3.irq_counter, 3, "No change without rising edge");

        mmc3.notify_a12(false);
        mmc3.notify_a12(true); // Edge 2: decrement to 2
        assert_eq!(mmc3.irq_counter, 2);

        mmc3.notify_a12(false);
        mmc3.notify_a12(true); // Edge 3: decrement to 1
        assert_eq!(mmc3.irq_counter, 1);

        mmc3.notify_a12(false);
        mmc3.notify_a12(true); // Edge 4: decrement to 0, fire IRQ
        assert_eq!(mmc3.irq_counter, 0);
        assert!(mmc3.take_irq_pending());
    }

    #[test]
    fn mmc3_bank_select_register_wrapping() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Bank select register should only use lower 3 bits (0-7)
        mmc3.write_prg(0x8000, 0xFF, &mut ppu, 0); // All bits set
        assert_eq!(mmc3.bank_select, 0x07, "Bank select should mask to 3 bits");

        // Verify we can still write to bank register 7
        mmc3.write_prg(0x8001, 0x42, &mut ppu, 0);
        assert_eq!(mmc3.bank_regs[7], 0x42);

        // Try selecting register 8 (should wrap to 0)
        mmc3.write_prg(0x8000, 0x08, &mut ppu, 0);
        assert_eq!(mmc3.bank_select, 0x00, "Register 8 should wrap to 0");
    }

    #[test]
    fn mmc3_mirroring_changes() {
        let cart = Cartridge::new_test(
            vec![0; 0x4000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let initial_mirroring = ppu.get_mirroring();
        assert_eq!(initial_mirroring, Mirroring::Horizontal);

        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Switch to vertical mirroring (bit 0 = 0)
        mmc3.write_prg(0xA000, 0, &mut ppu, 0);
        assert_eq!(ppu.get_mirroring(), Mirroring::Vertical);

        // Switch back to horizontal (bit 0 = 1)
        mmc3.write_prg(0xA000, 1, &mut ppu, 0);
        assert_eq!(ppu.get_mirroring(), Mirroring::Horizontal);

        // Verify other bits are ignored
        mmc3.write_prg(0xA000, 0xFE, &mut ppu, 0); // All bits except bit 0
        assert_eq!(
            ppu.get_mirroring(),
            Mirroring::Vertical,
            "Only bit 0 should matter"
        );
    }

    #[test]
    fn mmc3_irq_reload_clears_counter_immediately() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set latch to 5
        mmc3.write_prg(0xC000, 5, &mut ppu, 0);
        mmc3.write_prg(0xC001, 0, &mut ppu, 0); // Reload
        mmc3.write_prg(0xE001, 0, &mut ppu, 0); // Enable

        // First A12 edge: reload to 5
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert_eq!(mmc3.irq_counter, 5);

        // Decrement a few times
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert_eq!(mmc3.irq_counter, 4);

        // Write to $C001 - should clear counter immediately
        mmc3.write_prg(0xC001, 0, &mut ppu, 0);
        assert_eq!(
            mmc3.irq_counter, 0,
            "Writing to $C001 should clear counter immediately"
        );
        assert!(mmc3.irq_reload, "Reload flag should be set");

        // Next A12 edge should reload from latch
        mmc3.notify_a12(false);
        mmc3.notify_a12(true);
        assert_eq!(mmc3.irq_counter, 5, "Counter should reload from latch");
        assert!(!mmc3.irq_reload, "Reload flag should be cleared");
    }

    #[test]
    fn mmc3_prg_bank_wrapping() {
        // Test with only 4 banks (32KB ROM)
        let mut prg = vec![0; 0x8000]; // 4 banks
        for i in 0..4 {
            prg[i * 0x2000] = (0x10 + i) as u8;
        }

        let cart = Cartridge::new_test(prg, vec![], 4, Mirroring::Horizontal, TimingMode::Ntsc);

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Try to set R6 to bank 10 (should wrap to bank 2)
        mmc3.write_prg(0x8000, 6, &mut ppu, 0);
        mmc3.write_prg(0x8001, 10, &mut ppu, 0);

        // 10 % 4 = 2, so should read bank 2's data
        assert_eq!(mmc3.read_prg(0x8000), 0x12, "Bank should wrap with modulo");
    }

    #[test]
    fn mmc3_sequential_bank_register_writes() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x4000],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Write to all 8 bank registers in sequence
        for i in 0..8 {
            mmc3.write_prg(0x8000, i, &mut ppu, 0); // Select register i
            mmc3.write_prg(0x8001, (i * 2) as u8, &mut ppu, 0); // Write value i*2
        }

        // Verify all registers were set correctly
        for i in 0..8 {
            assert_eq!(
                mmc3.bank_regs[i as usize],
                (i * 2) as u8,
                "Register {} should be {}",
                i,
                i * 2
            );
        }
    }

    #[test]
    fn mmc3_chr_bank_odd_count_wrapping() {
        // Test with an odd number of CHR banks to ensure r0+1 and r1+1 wrap correctly
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x1C00],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // chr_count should be 7
        assert_eq!(mmc3.chr_bank_count(), 7);

        // Set R0 to 6 (even) - (6 & 0xFE) = 6, 6 % 7 = 6, (6+1) % 7 = 0
        mmc3.write_prg(0x8000, 0, &mut ppu, 0);
        mmc3.write_prg(0x8001, 6, &mut ppu, 0);

        // Banks should be [6, 0, ...] due to wrapping
        assert_eq!(mmc3.chr_banks[0], 6);
        assert_eq!(
            mmc3.chr_banks[1], 0,
            "Bank 7 should wrap to 0 for odd bank count"
        );

        // Set R1 to 4 - (4 & 0xFE) = 4, 4 % 7 = 4, (4+1) % 7 = 5
        mmc3.write_prg(0x8000, 1, &mut ppu, 0);
        mmc3.write_prg(0x8001, 4, &mut ppu, 0);

        assert_eq!(mmc3.chr_banks[2], 4);
        assert_eq!(mmc3.chr_banks[3], 5);

        // Try setting R0 to 8 - (8 & 0xFE) = 8, 8 % 7 = 1, (1+1) % 7 = 2
        mmc3.write_prg(0x8000, 0, &mut ppu, 0);
        mmc3.write_prg(0x8001, 8, &mut ppu, 0);

        assert_eq!(mmc3.chr_banks[0], 1, "8 & 0xFE = 8, 8 % 7 = 1");
        assert_eq!(mmc3.chr_banks[1], 2, "(1 + 1) % 7 = 2");
    }

    // ============================================================================
    // CRITICAL REGRESSION TESTS - DO NOT DELETE OR MODIFY
    // These tests verify fixes for Super Mario Bros. 3 and other games
    // ============================================================================

    #[test]
    fn regression_mmc3_prg_r7_at_a000_mode0() {
        // REGRESSION TEST: Verify R7 is at $A000 in mode 0, not at $C000
        // This was the bug that broke Super Mario Bros. 3
        // Reference: Fixed 2024-12-21
        let mut prg = vec![0; 0x10000]; // 8 banks
        for i in 0..8 {
            prg[i * 0x2000] = (0x10 + i) as u8;
        }

        let cart = Cartridge::new_test(prg, vec![], 4, Mirroring::Horizontal, TimingMode::Ntsc);

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set R6=2, R7=3
        mmc3.write_prg(0x8000, 6, &mut ppu, 0);
        mmc3.write_prg(0x8001, 2, &mut ppu, 0);
        mmc3.write_prg(0x8000, 7, &mut ppu, 0);
        mmc3.write_prg(0x8001, 3, &mut ppu, 0);

        // Ensure we're in mode 0
        assert!(!mmc3.prg_mode);

        // Mode 0 MUST be: R6 at $8000, R7 at $A000, (-2) at $C000, (-1) at $E000
        assert_eq!(
            mmc3.read_prg(0x8000),
            0x12,
            "Mode 0: R6 (bank 2) must be at $8000"
        );
        assert_eq!(
            mmc3.read_prg(0xA000),
            0x13,
            "Mode 0: R7 (bank 3) MUST be at $A000 - this is critical for SMB3!"
        );
        assert_eq!(
            mmc3.read_prg(0xC000),
            0x16,
            "Mode 0: Bank 6 (second last) must be at $C000"
        );
        assert_eq!(
            mmc3.read_prg(0xE000),
            0x17,
            "Mode 0: Bank 7 (last) must be at $E000"
        );
    }

    #[test]
    fn regression_mmc3_prg_r7_at_a000_mode1() {
        // REGRESSION TEST: Verify R7 stays at $A000 in mode 1, R6 moves to $C000
        // Reference: Fixed 2024-12-21
        let mut prg = vec![0; 0x10000]; // 8 banks
        for i in 0..8 {
            prg[i * 0x2000] = (0x10 + i) as u8;
        }

        let cart = Cartridge::new_test(prg, vec![], 4, Mirroring::Horizontal, TimingMode::Ntsc);

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Set R6=2, R7=3
        mmc3.write_prg(0x8000, 6, &mut ppu, 0);
        mmc3.write_prg(0x8001, 2, &mut ppu, 0);
        mmc3.write_prg(0x8000, 7, &mut ppu, 0);
        mmc3.write_prg(0x8001, 3, &mut ppu, 0);

        // Switch to mode 1
        mmc3.write_prg(0x8000, 0x40, &mut ppu, 0);
        assert!(mmc3.prg_mode);

        // Mode 1 MUST be: (-2) at $8000, R7 at $A000, R6 at $C000, (-1) at $E000
        assert_eq!(
            mmc3.read_prg(0x8000),
            0x16,
            "Mode 1: Bank 6 (second last) must be at $8000"
        );
        assert_eq!(
            mmc3.read_prg(0xA000),
            0x13,
            "Mode 1: R7 (bank 3) MUST stay at $A000"
        );
        assert_eq!(
            mmc3.read_prg(0xC000),
            0x12,
            "Mode 1: R6 (bank 2) must be at $C000"
        );
        assert_eq!(
            mmc3.read_prg(0xE000),
            0x17,
            "Mode 1: Bank 7 (last) must be at $E000"
        );
    }

    #[test]
    fn regression_mmc3_prg_ram_protection_default() {
        // REGRESSION TEST: Verify PRG RAM protection defaults to enabled+writable
        // Reference: Fixed 2024-12-21
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mmc3 = Mmc3::new(cart, &mut ppu);

        let (enabled, writable) = mmc3.wram_access();
        assert!(enabled, "PRG RAM should be enabled by default");
        assert!(writable, "PRG RAM should be writable by default");
    }

    #[test]
    fn regression_mmc3_prg_ram_protection_write() {
        // REGRESSION TEST: Verify PRG RAM protection register ($A001) works correctly
        // Reference: Fixed 2024-12-21
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Disable chip (bit 7 = 0)
        mmc3.write_prg(0xA001, 0x00, &mut ppu, 0);
        let (enabled, writable) = mmc3.wram_access();
        assert!(!enabled, "PRG RAM should be disabled when bit 7 is 0");
        assert!(!writable, "PRG RAM should not be writable when disabled");

        // Enable chip, deny writes (bit 7 = 1, bit 6 = 1)
        mmc3.write_prg(0xA001, 0xC0, &mut ppu, 0);
        let (enabled, writable) = mmc3.wram_access();
        assert!(enabled, "PRG RAM should be enabled when bit 7 is 1");
        assert!(!writable, "PRG RAM writes should be denied when bit 6 is 1");

        // Enable chip, allow writes (bit 7 = 1, bit 6 = 0)
        mmc3.write_prg(0xA001, 0x80, &mut ppu, 0);
        let (enabled, writable) = mmc3.wram_access();
        assert!(enabled, "PRG RAM should be enabled when bit 7 is 1");
        assert!(writable, "PRG RAM writes should be allowed when bit 6 is 0");
    }

    #[test]
    fn mmc3_nametable_mirroring_horizontal() {
        // Test that MMC3 horizontal mirroring works correctly for nametable access
        // Horizontal: $2000 and $2400 map together, $2800 and $2C00 map together
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let _mmc3 = Mmc3::new(cart, &mut ppu);

        // Write to nametable 0 ($2000)
        ppu.write_register(6, 0x20);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xAA);

        // Write to nametable 1 ($2400) - should mirror to same location as NT0
        ppu.write_register(6, 0x24);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xBB);

        // Write to nametable 2 ($2800)
        ppu.write_register(6, 0x28);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xCC);

        // Write to nametable 3 ($2C00) - should mirror to same location as NT2
        ppu.write_register(6, 0x2C);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xDD);

        // Read and verify mirroring
        ppu.vram_addr.set(0x2000);
        let _ = ppu.read_register(7);
        let val_2000 = ppu.read_register(7);

        ppu.vram_addr.set(0x2400);
        let _ = ppu.read_register(7);
        let val_2400 = ppu.read_register(7);

        ppu.vram_addr.set(0x2800);
        let _ = ppu.read_register(7);
        let val_2800 = ppu.read_register(7);

        ppu.vram_addr.set(0x2C00);
        let _ = ppu.read_register(7);
        let val_2c00 = ppu.read_register(7);

        assert_eq!(
            val_2000, 0xBB,
            "MMC3 Horizontal: $2000 should mirror to $2400"
        );
        assert_eq!(
            val_2400, 0xBB,
            "MMC3 Horizontal: $2400 should mirror to $2000"
        );
        assert_eq!(
            val_2800, 0xDD,
            "MMC3 Horizontal: $2800 should mirror to $2C00"
        );
        assert_eq!(
            val_2c00, 0xDD,
            "MMC3 Horizontal: $2C00 should mirror to $2800"
        );
    }

    #[test]
    fn mmc3_nametable_mirroring_vertical() {
        // Test that MMC3 vertical mirroring works correctly for nametable access
        // Vertical: $2000 and $2800 map together, $2400 and $2C00 map together
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::Vertical,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Vertical, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let _mmc3 = Mmc3::new(cart, &mut ppu);

        // Write to all four nametables
        ppu.write_register(6, 0x20);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xAA);

        ppu.write_register(6, 0x24);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xBB);

        ppu.write_register(6, 0x28);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xCC);

        ppu.write_register(6, 0x2C);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xDD);

        // Read and verify vertical mirroring
        ppu.vram_addr.set(0x2000);
        let _ = ppu.read_register(7);
        let val_2000 = ppu.read_register(7);

        ppu.vram_addr.set(0x2800);
        let _ = ppu.read_register(7);
        let val_2800 = ppu.read_register(7);

        ppu.vram_addr.set(0x2400);
        let _ = ppu.read_register(7);
        let val_2400 = ppu.read_register(7);

        ppu.vram_addr.set(0x2C00);
        let _ = ppu.read_register(7);
        let val_2c00 = ppu.read_register(7);

        assert_eq!(
            val_2000, 0xCC,
            "MMC3 Vertical: $2000 should mirror to $2800"
        );
        assert_eq!(
            val_2800, 0xCC,
            "MMC3 Vertical: $2800 should mirror to $2000"
        );
        assert_eq!(
            val_2400, 0xDD,
            "MMC3 Vertical: $2400 should mirror to $2C00"
        );
        assert_eq!(
            val_2c00, 0xDD,
            "MMC3 Vertical: $2C00 should mirror to $2400"
        );
    }

    #[test]
    fn mmc3_nametable_mirroring_four_screen() {
        // Test that MMC3 4-screen mirroring works with 4KB VRAM
        // Games like Rad Racer II use 4-screen mirroring with MMC3
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::FourScreen,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::FourScreen, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let _mmc3 = Mmc3::new(cart, &mut ppu);

        // Verify 4KB VRAM was allocated
        assert_eq!(
            ppu.vram.len(),
            0x1000,
            "FourScreen mirroring should allocate 4KB VRAM"
        );

        // Write unique values to all four nametables
        ppu.write_register(6, 0x20);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xAA);

        ppu.write_register(6, 0x24);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xBB);

        ppu.write_register(6, 0x28);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xCC);

        ppu.write_register(6, 0x2C);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xDD);

        // With 4KB VRAM, all four nametables should be independent
        ppu.vram_addr.set(0x2000);
        let _ = ppu.read_register(7);
        let val_2000 = ppu.read_register(7);

        ppu.vram_addr.set(0x2800);
        let _ = ppu.read_register(7);
        let val_2800 = ppu.read_register(7);

        ppu.vram_addr.set(0x2400);
        let _ = ppu.read_register(7);
        let val_2400 = ppu.read_register(7);

        ppu.vram_addr.set(0x2C00);
        let _ = ppu.read_register(7);
        let val_2c00 = ppu.read_register(7);

        // All four nametables should be independent with 4KB VRAM
        assert_eq!(
            val_2000, 0xAA,
            "MMC3 FourScreen: $2000 should be independent"
        );
        assert_eq!(
            val_2400, 0xBB,
            "MMC3 FourScreen: $2400 should be independent"
        );
        assert_eq!(
            val_2800, 0xCC,
            "MMC3 FourScreen: $2800 should be independent"
        );
        assert_eq!(
            val_2c00, 0xDD,
            "MMC3 FourScreen: $2C00 should be independent"
        );
    }

    #[test]
    fn mmc3_dynamic_mirroring_control() {
        // Test MMC3's ability to switch mirroring modes at runtime via $A000
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Verify initial mirroring is horizontal
        assert_eq!(ppu.get_mirroring(), Mirroring::Horizontal);

        // Write to $A000 to switch to vertical (bit 0 = 0)
        mmc3.write_prg(0xA000, 0x00, &mut ppu, 0);
        assert_eq!(
            ppu.get_mirroring(),
            Mirroring::Vertical,
            "MMC3 should switch to vertical mirroring when bit 0 = 0"
        );

        // Write to nametable while in vertical mode
        ppu.write_register(6, 0x20);
        ppu.write_register(6, 0x10);
        ppu.write_register(7, 0x55);

        // Switch back to horizontal (bit 0 = 1)
        mmc3.write_prg(0xA000, 0x01, &mut ppu, 0);
        assert_eq!(
            ppu.get_mirroring(),
            Mirroring::Horizontal,
            "MMC3 should switch to horizontal mirroring when bit 0 = 1"
        );

        // Data should still be accessible
        ppu.vram_addr.set(0x2010);
        let _ = ppu.read_register(7);
        let val = ppu.read_register(7);
        assert_eq!(
            val, 0x55,
            "Nametable data should be preserved after mirroring switch"
        );
    }

    #[test]
    fn mmc3_attribute_table_mirroring() {
        // Test that MMC3 attribute tables follow the same mirroring rules
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let _mmc3 = Mmc3::new(cart, &mut ppu);

        // Write to attribute table in nametable 0 ($23C0)
        ppu.write_register(6, 0x23);
        ppu.write_register(6, 0xC0);
        ppu.write_register(7, 0xAA);

        // Read from attribute table in nametable 1 (should mirror)
        ppu.vram_addr.set(0x27C0);
        let _ = ppu.read_register(7);
        let val = ppu.read_register(7);

        assert_eq!(
            val, 0xAA,
            "MMC3 Horizontal: attribute tables should mirror like nametables"
        );
    }

    #[test]
    fn mmc3_four_screen_ignores_mirroring_control() {
        // CRITICAL: Test that MMC3 with 4-screen VRAM ignores $A000 mirroring control
        // Games like Rad Racer 2 have extra VRAM chips on the cartridge board
        // and must keep 4-screen mode regardless of $A000 writes
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::FourScreen,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::FourScreen, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Verify initial 4-screen mirroring
        assert_eq!(
            ppu.get_mirroring(),
            Mirroring::FourScreen,
            "MMC3 should start with 4-screen mirroring from header"
        );

        // Write unique values to all four nametables
        ppu.write_register(6, 0x20);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xAA); // NT0

        ppu.write_register(6, 0x24);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xBB); // NT1

        ppu.write_register(6, 0x28);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xCC); // NT2

        ppu.write_register(6, 0x2C);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xDD); // NT3

        // Try to switch to horizontal mirroring via $A000
        // This should be IGNORED because cartridge has 4-screen VRAM
        mmc3.write_prg(0xA000, 0x01, &mut ppu, 0);

        // Verify mirroring is still 4-screen
        assert_eq!(
            ppu.get_mirroring(),
            Mirroring::FourScreen,
            "MMC3 with 4-screen VRAM should IGNORE $A000 mirroring control"
        );

        // Verify all four nametables are still independent
        ppu.vram_addr.set(0x2000);
        let _ = ppu.read_register(7);
        let val_2000 = ppu.read_register(7);

        ppu.vram_addr.set(0x2400);
        let _ = ppu.read_register(7);
        let val_2400 = ppu.read_register(7);

        ppu.vram_addr.set(0x2800);
        let _ = ppu.read_register(7);
        let val_2800 = ppu.read_register(7);

        ppu.vram_addr.set(0x2C00);
        let _ = ppu.read_register(7);
        let val_2c00 = ppu.read_register(7);

        assert_eq!(val_2000, 0xAA, "NT0 should be independent");
        assert_eq!(val_2400, 0xBB, "NT1 should be independent");
        assert_eq!(val_2800, 0xCC, "NT2 should be independent");
        assert_eq!(val_2c00, 0xDD, "NT3 should be independent");

        // Try switching to vertical too
        mmc3.write_prg(0xA000, 0x00, &mut ppu, 0);
        assert_eq!(
            ppu.get_mirroring(),
            Mirroring::FourScreen,
            "MMC3 with 4-screen VRAM should still ignore $A000 writes"
        );
    }

    #[test]
    fn mmc3_four_screen_writes_to_all_nametables() {
        // Test that writes to all four nametables work correctly with 4-screen VRAM
        // This is critical for games like Rad Racer 2
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::FourScreen,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::FourScreen, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let _mmc3 = Mmc3::new(cart, &mut ppu);

        // Verify 4KB VRAM was allocated (critical for 4-screen mode)
        assert_eq!(ppu.vram.len(), 0x1000, "4-screen mode must have 4KB VRAM");

        // Write to all four nametables at the same offset to verify independence
        // NT0 at $2100
        ppu.write_register(6, 0x21);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xAA);

        // NT1 at $2500
        ppu.write_register(6, 0x25);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xBB);

        // NT2 at $2900
        ppu.write_register(6, 0x29);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xCC);

        // NT3 at $2D00
        ppu.write_register(6, 0x2D);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xDD);

        // Read back and verify all four nametables retained their unique values
        ppu.vram_addr.set(0x2100);
        let _ = ppu.read_register(7);
        let val0 = ppu.read_register(7);

        ppu.vram_addr.set(0x2500);
        let _ = ppu.read_register(7);
        let val1 = ppu.read_register(7);

        ppu.vram_addr.set(0x2900);
        let _ = ppu.read_register(7);
        let val2 = ppu.read_register(7);

        ppu.vram_addr.set(0x2D00);
        let _ = ppu.read_register(7);
        let val3 = ppu.read_register(7);

        assert_eq!(
            val0, 0xAA,
            "NT0 writes must be independent in 4-screen mode"
        );
        assert_eq!(
            val1, 0xBB,
            "NT1 writes must be independent in 4-screen mode"
        );
        assert_eq!(
            val2, 0xCC,
            "NT2 writes must be independent in 4-screen mode"
        );
        assert_eq!(
            val3, 0xDD,
            "NT3 writes must be independent in 4-screen mode"
        );

        // Verify VRAM layout: each nametable at correct offset
        // NT0: 0x000-0x3FF, NT1: 0x400-0x7FF, NT2: 0x800-0xBFF, NT3: 0xC00-0xFFF
        assert_eq!(ppu.vram[0x100], 0xAA, "NT0 in VRAM at correct offset");
        assert_eq!(ppu.vram[0x500], 0xBB, "NT1 in VRAM at correct offset");
        assert_eq!(ppu.vram[0x900], 0xCC, "NT2 in VRAM at correct offset");
        assert_eq!(ppu.vram[0xD00], 0xDD, "NT3 in VRAM at correct offset");
    }

    #[test]
    fn mmc3_non_four_screen_allows_mirroring_control() {
        // Test that MMC3 WITHOUT 4-screen VRAM can still use $A000 to control mirroring
        // This is the case for games like F1 Sensation
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![],
            4,
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );

        let mut ppu = Ppu::new(vec![], Mirroring::Horizontal, TimingMode::Ntsc);
        ppu.clear_first_frame_lock();
        let mut mmc3 = Mmc3::new(cart, &mut ppu);

        // Verify initial horizontal mirroring and 2KB VRAM
        assert_eq!(ppu.get_mirroring(), Mirroring::Horizontal);
        assert_eq!(ppu.vram.len(), 0x800, "Non-4-screen mode uses 2KB VRAM");

        // Write to NT0 and verify it mirrors to NT1 (horizontal mirroring)
        ppu.write_register(6, 0x20);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xAA);

        ppu.vram_addr.set(0x2400);
        let _ = ppu.read_register(7);
        let val = ppu.read_register(7);
        assert_eq!(val, 0xAA, "Horizontal: NT0 and NT1 should mirror");

        // Switch to vertical mirroring via $A000
        mmc3.write_prg(0xA000, 0x00, &mut ppu, 0);
        assert_eq!(
            ppu.get_mirroring(),
            Mirroring::Vertical,
            "MMC3 without 4-screen VRAM MUST allow $A000 mirroring control"
        );

        // Clear nametables
        for addr in 0x2000..0x3000 {
            ppu.vram_addr.set(addr);
            ppu.write_register(7, 0x00);
        }

        // Write to NT0 again
        ppu.write_register(6, 0x20);
        ppu.write_register(6, 0x00);
        ppu.write_register(7, 0xBB);

        // Now NT0 should mirror to NT2 (vertical mirroring), not NT1
        ppu.vram_addr.set(0x2400);
        let _ = ppu.read_register(7);
        let val_nt1 = ppu.read_register(7);

        ppu.vram_addr.set(0x2800);
        let _ = ppu.read_register(7);
        let val_nt2 = ppu.read_register(7);

        assert_eq!(val_nt1, 0x00, "Vertical: NT0 and NT1 should NOT mirror");
        assert_eq!(val_nt2, 0xBB, "Vertical: NT0 and NT2 SHOULD mirror");

        // Switch back to horizontal
        mmc3.write_prg(0xA000, 0x01, &mut ppu, 0);
        assert_eq!(ppu.get_mirroring(), Mirroring::Horizontal);
    }
}

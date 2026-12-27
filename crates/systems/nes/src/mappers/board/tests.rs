use super::*;
use crate::mappers::Mapper;
use emu_core::apu::TimingMode;

/// A board where the first byte of each 8 KB of program, and of each 1 KB of
/// patterns, is its number
struct Machine {
    board: Board,
    ppu: Ppu,
    instruction: u64,
}

fn cart(mapper: u16, submapper: u8, prg_kb: usize, chr_kb: usize) -> Cartridge {
    let numbered = |size_kb: usize, bank: usize| {
        let mut rom = vec![0; size_kb * 0x400];
        for (number, bank) in rom.chunks_mut(bank).enumerate() {
            bank[0] = number as u8;
        }
        rom
    };
    let (prg, chr) = (numbered(prg_kb, 0x2000), numbered(chr_kb, 0x400));
    let mut cart = Cartridge::new_test(prg, chr, 0, Mirroring::Vertical, TimingMode::Ntsc);
    cart.mapper = mapper;
    cart.submapper = submapper;
    cart
}

impl Machine {
    fn new(mapper: u16, submapper: u8, prg_kb: usize, chr_kb: usize) -> Self {
        Self::with(cart(mapper, submapper, prg_kb, chr_kb))
    }

    fn with(cart: Cartridge) -> Self {
        let mut ppu = Ppu::new(vec![], Mirroring::Vertical, TimingMode::Ntsc);
        let board = Board::new(cart, &mut ppu)
            .unwrap_or_else(|cart| panic!("mapper {} is not a board", cart.mapper));
        Self {
            board,
            ppu,
            instruction: 0,
        }
    }

    fn write(&mut self, writes: &[(u16, u8)]) {
        for &(address, value) in writes {
            self.instruction += 1;
            self.board
                .write(address, value, self.instruction, &mut self.ppu);
        }
    }

    fn prg(&self) -> [u8; 4] {
        [0x8000, 0xA000, 0xC000, 0xE000].map(|address| self.board.read_prg(address))
    }

    fn chr(&self) -> [u8; 8] {
        std::array::from_fn(|window| self.ppu.chr[window * 0x400])
    }

    /// CPU cycles until the interrupt, one at a time
    fn cycles_to_irq(&mut self) -> u32 {
        (1..100_000)
            .find(|_| {
                self.board.clock(1);
                self.board.irq()
            })
            .expect("no interrupt")
    }
}

/// The eight windows that show an 8 KB bank
fn chr_8k(bank: u8) -> [u8; 8] {
    std::array::from_fn(|window| bank * 8 + window as u8)
}

#[test]
fn boards_with_one_register_select_their_banks() {
    // Mapper, submapper, write, program banks, 8 KB pattern bank and mirroring.
    // Checked against another emulator with a program that reads the banks.
    use Mirroring::{Horizontal, SingleScreenLower, SingleScreenUpper, Vertical};
    #[rustfmt::skip]
    let expected = [
        (66, 0, (0x8000, 0x21), [8, 9, 10, 11], 1, Vertical),
        (70, 0, (0x8000, 0x23), [4, 5, 14, 15], 3, Vertical),
        (72, 0, (0x8000, 0xC2), [4, 5, 14, 15], 2, Vertical),
        (78, 1, (0x8000, 0x2A), [4, 5, 14, 15], 2, SingleScreenUpper),
        (78, 3, (0x8000, 0x22), [4, 5, 14, 15], 2, Horizontal),
        (79, 0, (0x4100, 0x0B), [4, 5, 6, 7], 3, Vertical),
        (86, 0, (0x6000, 0x51), [4, 5, 6, 7], 5, Vertical),
        (87, 0, (0x6000, 0x01), [0, 1, 2, 3], 2, Vertical),
        (89, 0, (0x8000, 0xA9), [4, 5, 14, 15], 9, SingleScreenUpper),
        (92, 0, (0x8000, 0xC2), [0, 1, 4, 5], 2, Vertical),
        (93, 0, (0x8000, 0x21), [4, 5, 14, 15], 0, Vertical),
        (94, 0, (0x8000, 0x08), [4, 5, 14, 15], 0, Vertical),
        (97, 0, (0x8000, 0x42), [14, 15, 4, 5], 0, Horizontal),
        (101, 0, (0x6000, 0x01), [0, 1, 2, 3], 1, Vertical),
        (113, 0, (0x4100, 0x4B), [4, 5, 6, 7], 11, Horizontal),
        (140, 0, (0x6000, 0x13), [4, 5, 6, 7], 3, Vertical),
        (144, 0, (0x8000, 0x31), [4, 5, 6, 7], 3, Vertical),
        (146, 0, (0x4100, 0x0B), [4, 5, 6, 7], 3, Vertical),
        (148, 0, (0x8000, 0x0B), [4, 5, 6, 7], 3, Vertical),
        (152, 0, (0x8000, 0x23), [4, 5, 14, 15], 3, SingleScreenLower),
        (180, 0, (0x8000, 0x02), [0, 1, 4, 5], 0, Vertical),
    ];
    for (mapper, submapper, write, prg, chr, mirroring) in expected {
        let mut machine = Machine::new(mapper, submapper, 128, 128);
        machine.write(&[write]);
        assert_eq!(machine.prg(), prg, "program of mapper {mapper}");
        assert_eq!(machine.chr(), chr_8k(chr), "patterns of mapper {mapper}");
        let shown = machine.ppu.get_mirroring();
        assert_eq!(shown, mirroring, "mirroring of mapper {mapper}");
    }
}

#[test]
fn registers_outside_the_rom_do_not_answer_there() {
    for mapper in [79, 86, 87, 101, 113, 140, 146, 184] {
        let mut machine = Machine::new(mapper, 0, 128, 64);
        let before = (machine.prg(), machine.chr());
        machine.write(&[(0x8000, 0xFF), (0x5E00, 0xFF)]);
        assert_eq!((machine.prg(), machine.chr()), before, "mapper {mapper}");
    }
}

#[test]
fn sunsoft_1_has_the_upper_half_of_the_rom_on_the_right() {
    let mut machine = Machine::new(184, 0, 32, 32);
    machine.write(&[(0x6000, 0x12)]);
    assert_eq!(machine.chr(), [8, 9, 10, 11, 20, 21, 22, 23]);
}

#[test]
fn protected_cnrom_hides_the_patterns_until_it_is_unlocked() {
    let mut machine = Machine::new(185, 0, 32, 8);
    machine.write(&[(0x8000, 0x13)]);
    assert_eq!(machine.chr(), [0xFF; 8]);
    machine.write(&[(0x8000, 0x11)]);
    assert_eq!(machine.chr(), chr_8k(0));

    let mut machine = Machine::new(185, 6, 32, 8);
    machine.write(&[(0x8000, 1)]);
    assert_eq!(machine.chr(), [0xFF; 8]);
    machine.write(&[(0x8000, 2)]);
    assert_eq!(machine.chr(), chr_8k(0));
}

#[test]
fn quattro_selects_one_of_four_games_and_its_bank() {
    let mut machine = Machine::new(232, 0, 256, 0);
    machine.write(&[(0x8000, 0x08), (0xC000, 2)]);
    assert_eq!(machine.prg(), [12, 13, 14, 15]);
    let mut aladdin = Machine::new(232, 1, 256, 0);
    aladdin.write(&[(0x8000, 0x08), (0xC000, 2)]);
    assert_eq!(aladdin.prg(), [20, 21, 22, 23]);
}

#[test]
fn pattern_ram_has_banks() {
    for (mapper, bank_1) in [(13, 1), (30, 0x20)] {
        let mut machine = Machine::new(mapper, 0, 32, 0);
        machine.ppu.clear_first_frame_lock();
        machine.write(&[(0x8000, 0)]);
        let store = |machine: &mut Machine, value| {
            machine.ppu.write_register(0x2006, 0x10);
            machine.ppu.write_register(0x2006, 0x00);
            machine.ppu.write_register(0x2007, value);
        };
        store(&mut machine, 0x11);
        machine.write(&[(0x8000, bank_1)]);
        store(&mut machine, 0x22);
        machine.write(&[(0x8000, 0)]);
        assert_eq!(machine.ppu.chr[0x1000], 0x11, "mapper {mapper}");
        machine.write(&[(0x8000, bank_1)]);
        assert_eq!(machine.ppu.chr[0x1000], 0x22, "mapper {mapper}");
    }
}

/// Fill the registers of the 108 with 1 to 8 KB banks that tell them apart
const NAMCO_REGISTERS: [(u16, u8); 16] = [
    (0x8000, 0),
    (0x8001, 0x24),
    (0x8000, 1),
    (0x8001, 0x06),
    (0x8000, 2),
    (0x8001, 0x08),
    (0x8000, 3),
    (0x8001, 0x09),
    (0x8000, 4),
    (0x8001, 0x0A),
    (0x8000, 5),
    (0x8001, 0x0B),
    (0x8000, 6),
    (0x8001, 0x03),
    // The mode bits of MMC3 do not exist here
    (0x8000, 0xC7),
    (0x8001, 0x05),
];

#[test]
fn namco_108_has_no_modes_and_no_mirroring() {
    let mut machine = Machine::new(206, 0, 128, 64);
    machine.write(&NAMCO_REGISTERS);
    machine.write(&[(0xA000, 1)]);
    assert_eq!(machine.prg(), [3, 5, 14, 15]);
    assert_eq!(machine.chr(), [36, 37, 6, 7, 8, 9, 10, 11]);
    assert_eq!(machine.ppu.get_mirroring(), Mirroring::Vertical);
    let mut fixed = Machine::new(206, 1, 32, 64);
    fixed.write(&NAMCO_REGISTERS);
    assert_eq!(fixed.prg(), [0, 1, 2, 3]);
}

#[test]
fn boards_with_namco_108_connect_the_pattern_rom_differently() {
    let chr_of = |mapper| {
        let mut machine = Machine::new(mapper, 0, 128, 128);
        machine.write(&NAMCO_REGISTERS);
        (machine.chr(), machine.ppu.get_mirroring())
    };
    let halves = [36, 37, 6, 7, 72, 73, 74, 75];
    assert_eq!(chr_of(76).0, [16, 17, 18, 19, 20, 21, 22, 23]);
    assert_eq!(chr_of(88), (halves, Mirroring::Vertical));
    assert_eq!(chr_of(154), (halves, Mirroring::SingleScreenLower));
    let tables = Mirroring::PerTable([1, 1, 0, 0]);
    assert_eq!(chr_of(95), ([4, 5, 6, 7, 8, 9, 10, 11], tables));
}

#[test]
fn fme7_selects_banks_and_what_is_below_the_program() {
    let mut machine = Machine::new(69, 0, 256, 256);
    for command in 0..8 {
        machine.write(&[(0x8000, command), (0xA000, 0x40 + command)]);
    }
    machine.write(&[(0x8000, 9), (0xA000, 3), (0x8000, 0xA), (0xA000, 4)]);
    machine.write(&[(0x8000, 0xB), (0xA000, 5), (0x8000, 0xC), (0xA000, 3)]);
    assert_eq!(machine.prg(), [3, 4, 5, 31]);
    assert_eq!(machine.chr(), std::array::from_fn(|i| 0x40 + i as u8));
    assert_eq!(machine.ppu.get_mirroring(), Mirroring::SingleScreenUpper);
    for (value, low) in [
        (0x07, Low::Rom(7)),
        (0x47, Low::Nothing),
        (0xC0, Low::Ram(0)),
    ] {
        machine.write(&[(0x8000, 8), (0xA000, value)]);
        assert_eq!(machine.board.low(0x6000), low);
    }
}

#[test]
fn fme7_interrupts_when_its_counter_passes_zero() {
    let mut machine = Machine::new(69, 0, 128, 128);
    machine.write(&[(0x8000, 0xE), (0xA000, 0x34), (0x8000, 0xF), (0xA000, 0x12)]);
    machine.write(&[(0x8000, 0xD), (0xA000, 0x81)]);
    assert_eq!(machine.cycles_to_irq(), 0x1235);
    machine.write(&[(0xA000, 0x81)]);
    assert!(!machine.board.irq());
}

#[test]
fn sunsoft_5b_has_sound() {
    let mut machine = Machine::new(69, 0, 128, 128);
    // Channel A: a period of 10, only the tone, and the loudest volume
    for (register, value) in [(0, 10), (7, 0x3E), (8, 0xF)] {
        machine.write(&[(0xC000, register), (0xE000, value)]);
    }
    let levels: Vec<f64> = (0..3200).map(|_| machine.board.sound(1)).collect();
    let rises = levels.windows(2).filter(|pair| pair[0] < pair[1]).count();
    assert_eq!(rises, 10, "32 cycles for each step of the period");
    assert_eq!(levels.iter().copied().fold(0.0, f64::max), 0.354);
    // The upper bits of the register number turn writing off.
    machine.write(&[(0xC000, 0x18), (0xE000, 0)]);
    assert!(machine.board.sound(3200) > 0.1);
    machine.write(&[(0xC000, 8), (0xE000, 0)]);
    assert_eq!(machine.board.sound(3200), 0.0);
}

#[test]
fn vrc1_and_vrc3_select_banks() {
    let mut machine = Machine::new(75, 0, 128, 128);
    machine.write(&[(0x8000, 1), (0xA000, 2), (0xC000, 3), (0x9000, 0b101)]);
    machine.write(&[(0xE000, 4), (0xF000, 5)]);
    assert_eq!(machine.prg(), [1, 2, 3, 15]);
    assert_eq!(machine.chr(), [16, 17, 18, 19, 84, 85, 86, 87]);
    assert_eq!(machine.ppu.get_mirroring(), Mirroring::Horizontal);

    let mut machine = Machine::new(73, 0, 128, 0);
    machine.write(&[(0xF000, 3)]);
    assert_eq!(machine.prg(), [6, 7, 14, 15]);
    // The latch is written four bits at a time
    machine.write(&[(0x8000, 0), (0x9000, 0), (0xA000, 0xF), (0xB000, 0xF)]);
    machine.write(&[(0xC000, 2)]);
    assert_eq!(machine.cycles_to_irq(), 0x100);
}

#[test]
fn vrc4_boards_use_different_address_lines() {
    // Mapper, submapper and the addresses of the low and the high half of bank 1
    for (mapper, submapper, low, high) in [
        (21, 1, 0xB004, 0xB006),
        (21, 2, 0xB080, 0xB0C0),
        (21, 0, 0xB004, 0xB006),
        (21, 0, 0xB080, 0xB0C0),
        (23, 1, 0xB002, 0xB003),
        (23, 2, 0xB008, 0xB00C),
        (23, 0, 0xB008, 0xB00C),
        (25, 1, 0xB001, 0xB003),
        (25, 2, 0xB004, 0xB00C),
        (25, 0, 0xB001, 0xB003),
    ] {
        let mut machine = Machine::new(mapper, submapper, 128, 128);
        machine.write(&[(low, 5), (high, 2)]);
        let shown = machine.chr()[1];
        assert_eq!(shown, 0x25, "mapper {mapper}.{submapper} at {low:04X}");
    }
}

#[test]
fn vrc4_swaps_program_banks_and_vrc2_does_not() {
    let mut machine = Machine::new(23, 1, 128, 128);
    machine.write(&[(0x8000, 3), (0xA000, 4), (0x9002, 2)]);
    assert_eq!(machine.prg(), [14, 4, 3, 15]);
    let mut machine = Machine::new(22, 0, 128, 128);
    machine.write(&[(0x8000, 3), (0xA000, 4), (0x9002, 2)]);
    assert_eq!(machine.prg(), [3, 4, 14, 15]);
    // The lowest line of the pattern bank is not connected
    machine.write(&[(0xB000, 6)]);
    assert_eq!(machine.chr()[0], 3);
}

#[test]
fn vrc_timer_counts_cycles_or_lines() {
    let mut machine = Machine::new(23, 1, 128, 128);
    machine.write(&[(0xF000, 0xE), (0xF001, 0xF), (0xF002, 0b111)]);
    assert_eq!(machine.cycles_to_irq(), 2);
    machine.write(&[(0xF003, 0)]);
    assert!(!machine.board.irq());
    assert_eq!(machine.cycles_to_irq(), 2);
    // Two lines are 682 dots
    machine.write(&[(0xF002, 0b010)]);
    assert_eq!(machine.cycles_to_irq(), 228);
    // Without the bit for it, the timer stops when it is acknowledged
    machine.write(&[(0xF003, 0)]);
    machine.board.clock(1000);
    assert!(!machine.board.irq());
}

#[test]
fn vrc6_selects_banks() {
    for (mapper, second) in [(24, 0xD001), (26, 0xD002)] {
        let mut machine = Machine::new(mapper, 0, 256, 256);
        machine.write(&[(0x8000, 3), (0xC000, 9), (0xD000, 7), (second, 8)]);
        machine.write(&[(0xB003, 0x24)]);
        assert_eq!(machine.prg(), [6, 7, 9, 31]);
        assert_eq!(machine.chr()[..2], [7, 8]);
        assert_eq!(machine.ppu.get_mirroring(), Mirroring::Horizontal);
    }
}

#[test]
fn vrc6_has_sound() {
    let mut machine = Machine::new(24, 0, 128, 128);
    assert_eq!(machine.board.sound(1000), 0.0);
    // A pulse with volume 15, half of the time, with a period of 16 * 100
    machine.write(&[(0x9000, 0x7F), (0x9001, 99), (0x9002, 0x80)]);
    let levels: Vec<f64> = (0..1600).map(|_| machine.board.sound(1)).collect();
    let on = levels.iter().filter(|&&level| level > 0.0).count();
    assert_eq!(on, 800);
}

#[test]
fn unknown_board_is_an_error() {
    let mut ppu = Ppu::new(vec![], Mirroring::Vertical, TimingMode::Ntsc);
    let result = Mapper::from_cart(cart(1000, 0, 32, 8), &mut ppu);
    assert_eq!(result.err(), Some(1000));
}

/// Send a value to a register of MMC1
fn mmc1(machine: &mut Machine, register: u16, value: u8) {
    for bit in 0..5 {
        machine.write(&[(register, value >> bit & 1)]);
    }
}

#[test]
fn mmc1_has_four_ways_to_bank_the_program() {
    let mut machine = Machine::new(1, 0, 128, 128);
    assert_eq!(machine.prg(), [0, 1, 14, 15]);
    mmc1(&mut machine, 0xE000, 3);
    for (mode, prg) in [
        (0, [4, 5, 6, 7]),
        (1, [4, 5, 6, 7]),
        (2, [0, 1, 6, 7]),
        (3, [6, 7, 14, 15]),
    ] {
        mmc1(&mut machine, 0x8000, mode << 2);
        assert_eq!(machine.prg(), prg, "mode {mode}");
    }
    // The bank wraps at the end of the program
    let mut small = Machine::new(1, 0, 64, 8);
    mmc1(&mut small, 0xE000, 5);
    assert_eq!(small.prg(), [2, 3, 6, 7]);
}

#[test]
fn mmc1_banks_patterns_by_4_or_8_kb() {
    let mut machine = Machine::new(1, 0, 128, 128);
    mmc1(&mut machine, 0xA000, 5);
    mmc1(&mut machine, 0xC000, 9);
    assert_eq!(machine.chr(), chr_8k(2));
    mmc1(&mut machine, 0x8000, 0x1C);
    assert_eq!(machine.chr(), [20, 21, 22, 23, 36, 37, 38, 39]);
}

#[test]
fn mmc1_connects_the_nametables() {
    let mut machine = Machine::new(1, 0, 128, 128);
    for (value, mirroring) in [
        (0, Mirroring::SingleScreenLower),
        (1, Mirroring::SingleScreenUpper),
        (2, Mirroring::Vertical),
        (3, Mirroring::Horizontal),
    ] {
        mmc1(&mut machine, 0x8000, 0x0C | value);
        assert_eq!(machine.ppu.get_mirroring(), mirroring);
    }
}

#[test]
fn mmc1_forgets_the_bits_on_a_reset_and_ignores_double_writes() {
    let mut machine = Machine::new(1, 0, 128, 128);
    mmc1(&mut machine, 0x8000, 0);
    machine.write(&[(0xE000, 1), (0xE000, 1), (0xE000, 0x80)]);
    // The reset also fixes the last bank again
    assert_eq!(machine.prg(), [0, 1, 14, 15]);
    mmc1(&mut machine, 0xE000, 2);
    assert_eq!(machine.prg(), [4, 5, 14, 15]);
    // INC writes the old value and then the new one, and the chip sees the first
    for bit in [1, 1, 0, 0, 0] {
        machine.write(&[(0xE000, bit)]);
        let instruction = machine.instruction;
        let ppu = &mut machine.ppu;
        machine.board.write(0xE000, 0x80, instruction, ppu);
    }
    assert_eq!(machine.prg(), [6, 7, 14, 15]);
}

#[test]
fn mmc1_reaches_all_of_a_large_program() {
    let mut machine = Machine::new(1, 0, 512, 0);
    mmc1(&mut machine, 0xE000, 2);
    assert_eq!(machine.prg(), [4, 5, 30, 31]);
    mmc1(&mut machine, 0xA000, 0x10);
    assert_eq!(machine.prg(), [36, 37, 62, 63]);
    // SEROM has only 32 KB, which the chip is not connected to
    let mut machine = Machine::new(1, 5, 32, 32);
    mmc1(&mut machine, 0xE000, 1);
    assert_eq!(machine.prg(), [0, 1, 2, 3]);
}

#[test]
fn mmc1_selects_and_turns_off_ram() {
    let machine = |mapper, ram_kb: usize, chr_kb| {
        let mut cart = cart(mapper, 0, 128, chr_kb);
        cart.ram_size = ram_kb * 0x400;
        Machine::with(cart)
    };
    for (ram_kb, chr, bank) in [(8, 0x0C, 0), (16, 0x08, 1), (32, 0x0C, 3)] {
        let mut machine = machine(1, ram_kb, 0);
        mmc1(&mut machine, 0xA000, chr);
        assert_eq!(machine.board.low(0x6000), Low::Ram(bank), "{ram_kb} KB");
        mmc1(&mut machine, 0xE000, 0x10);
        assert_eq!(machine.board.low(0x6000), Low::Nothing);
    }
    // The first version of the chip has no such bit
    let mut first = machine(155, 8, 128);
    mmc1(&mut first, 0xE000, 0x10);
    assert_eq!(first.board.low(0x6000), Low::Ram(0));
    // SNROM has another one in the pattern bank, and boards with ROM do not
    for (chr_kb, low) in [(0, Low::Nothing), (128, Low::Ram(0))] {
        let mut machine = machine(1, 8, chr_kb);
        mmc1(&mut machine, 0xA000, 0x10);
        assert_eq!(machine.board.low(0x6000), low);
    }
}

#[test]
fn mmc2_and_mmc4_choose_patterns_by_the_tiles_that_are_read() {
    for (mapper, prg) in [(9, [3, 13, 14, 15]), (10, [6, 7, 14, 15])] {
        let mut machine = Machine::new(mapper, 0, 128, 128);
        machine.write(&[(0xA000, 3), (0xB000, 1), (0xC000, 2), (0xD000, 3)]);
        machine.write(&[(0xE000, 4), (0xF000, 1)]);
        assert_eq!(machine.prg(), prg);
        assert_eq!(machine.ppu.get_mirroring(), Mirroring::Horizontal);
        let mut banks_after = |address| {
            machine.board.chr_read(address);
            machine.board.update_chr(&mut machine.ppu);
            [machine.ppu.chr[0] / 4, machine.ppu.chr[0x1000] / 4]
        };
        assert_eq!(banks_after(0x0000), [2, 4]);
        assert_eq!(banks_after(0x0FD8), [1, 4]);
        // MMC2 looks at one line of the tile in the left half
        let other_line = if mapper == 9 { 1 } else { 2 };
        assert_eq!(banks_after(0x0FEB), [other_line, 4]);
        assert_eq!(banks_after(0x0FE8), [2, 4]);
        assert_eq!(banks_after(0x1FDB), [2, 3]);
        assert_eq!(banks_after(0x1FEF), [2, 4]);
    }
}

#[test]
fn mmc2_and_mmc4_change_banks_after_the_tile_that_chooses() {
    for mapper in [9, 10] {
        // Every byte is the number of its 4 KB bank
        let mut cart = cart(mapper, 0, 128, 128);
        cart.chr_rom = (0..0x20000).map(|i| (i / 0x1000) as u8).collect();
        let mut machine = Machine::with(cart);
        machine.write(&[(0xB000, 1), (0xC000, 2), (0xD000, 3), (0xE000, 4)]);
        let mut bank_of = |address| machine.board.chr_read(address);
        for (address, bank) in [
            (0x0000, 2),
            (0x0FD8, 2),
            (0x0000, 1),
            (0x0FE8, 1),
            (0x0000, 2),
            (0x1FD8, 4),
            (0x1000, 3),
        ] {
            assert_eq!(
                bank_of(address),
                Some(bank),
                "mapper {mapper}, {address:04X}"
            );
        }
    }
    let mut other = Machine::new(1, 0, 128, 128);
    assert_eq!(other.board.chr_read(0x0FD8), None);
}

#[test]
fn mmc5_has_four_sizes_of_program_and_pattern_banks() {
    let mut machine = Machine::new(5, 0, 256, 256);
    assert_eq!(machine.prg()[3], 31, "starts with the last bank");
    machine.write(&[
        (0x5114, 0x85),
        (0x5115, 0x8A),
        (0x5116, 0x8D),
        (0x5117, 0x96),
    ]);
    for (mode, prg) in [
        (0, [20, 21, 22, 23]),
        (1, [10, 11, 22, 23]),
        (2, [10, 11, 13, 22]),
        (3, [5, 10, 13, 22]),
    ] {
        machine.write(&[(0x5100, mode)]);
        assert_eq!(machine.prg(), prg, "mode {mode}");
    }
    for register in 0..12 {
        machine.write(&[(0x5120 + register, 16 + register as u8)]);
    }
    for (mode, chr, background) in [
        (0, [184, 191], [216, 223]),
        (1, [76, 95], [108, 111]),
        (2, [34, 47], [50, 55]),
        (3, [16, 23], [24, 27]),
    ] {
        machine.write(&[(0x5101, mode)]);
        let chr_ends = [machine.chr()[0], machine.chr()[7]];
        assert_eq!(chr_ends, chr, "mode {mode}");
        let shown = &machine.ppu.expansion.as_ref().unwrap().background;
        let ends = [shown[0], shown[0x1C00]];
        assert_eq!(ends, background, "background in mode {mode}");
    }
}

#[test]
fn mmc5_has_ram_in_the_program_area() {
    let mut machine = Machine::new(5, 0, 256, 256);
    machine.write(&[(0x5100, 3), (0x5113, 5), (0x5114, 0x02), (0x5115, 0x82)]);
    assert_eq!(machine.board.low(0x6000), Low::ReadOnlyRam(5));
    machine.write(&[(0x5102, 2), (0x5103, 1)]);
    assert_eq!(machine.board.low(0x6000), Low::Ram(5));
    assert_eq!(machine.board.ram_in_program(0x8000), Some(Low::Ram(2)));
    assert_eq!(machine.board.ram_in_program(0xA000), None);
    // 16 KB of RAM is two banks, and there is never RAM at the end
    machine.write(&[(0x5100, 1), (0x5115, 0x04), (0x5117, 0x00)]);
    assert_eq!(machine.board.ram_in_program(0xA000), Some(Low::Ram(5)));
    assert_eq!(machine.board.ram_in_program(0xE000), None);
}

#[test]
fn mmc5_counts_lines_and_multiplies() {
    let mut machine = Machine::new(5, 0, 256, 256);
    let read = |board: &mut Board, address| board.read_register(address, &machine.ppu);
    let board = &mut machine.board;
    board.write(
        0x5203,
        3,
        1,
        &mut Ppu::new(vec![], Mirroring::Vertical, TimingMode::Ntsc),
    );
    for _ in 0..3 {
        board.line(true);
    }
    assert_eq!(read(board, 0x5204), Some(0x40));
    board.line(true);
    assert!(!board.irq(), "not turned on");
    assert_eq!(read(board, 0x5204), Some(0xC0));
    assert_eq!(read(board, 0x5204), Some(0x40), "a read acknowledges");
    board.line(false);
    assert_eq!(read(board, 0x5204), Some(0));

    machine.write(&[(0x5204, 0x80), (0x5205, 200), (0x5206, 123)]);
    let board = &mut machine.board;
    for _ in 0..4 {
        board.line(true);
    }
    assert!(board.irq());
    let product = [0x5205, 0x5206].map(|address| board.read_register(address, &machine.ppu));
    assert_eq!(product, [Some(0x18), Some(0x60)]);
}

#[test]
fn mmc5_makes_nametables_of_its_ram_or_of_one_tile() {
    let mut machine = Machine::new(5, 0, 32, 8);
    machine.ppu.clear_first_frame_lock();
    let read = |machine: &mut Machine, address: u16| {
        machine.ppu.write_register(0x2006, (address >> 8) as u8);
        machine.ppu.write_register(0x2006, address as u8);
        machine.ppu.read_register(0x2007);
        machine.ppu.read_register(0x2007)
    };
    // The RAM and the fill, then the two screens of the console
    machine.write(&[(0x5104, 2), (0x5C21, 0x77), (0x5104, 0), (0x5105, 0x4E)]);
    machine.write(&[(0x5106, 0x33), (0x5107, 2)]);
    assert_eq!(read(&mut machine, 0x2021), 0x77);
    assert_eq!(read(&mut machine, 0x2421), 0x33);
    assert_eq!(read(&mut machine, 0x27C1), 0xAA);
    // The program cannot write to the fill
    machine.ppu.write_register(0x2006, 0x24);
    machine.ppu.write_register(0x2006, 0x21);
    machine.ppu.write_register(0x2007, 0x99);
    assert_eq!(read(&mut machine, 0x2421), 0x33);
    // As ordinary memory it is not a nametable
    machine.write(&[(0x5104, 2)]);
    assert_eq!(read(&mut machine, 0x2021), 0);
    let value = machine.board.read_register(0x5C21, &machine.ppu);
    assert_eq!(value, Some(0x77));
}

#[test]
fn mmc5_has_two_pulses_and_a_level() {
    let mut machine = Machine::new(5, 0, 32, 8);
    assert_eq!(machine.board.sound(100), 0.0);
    machine.write(&[(0x5015, 1), (0x5000, 0xBF), (0x5002, 49), (0x5003, 0)]);
    let levels: Vec<f64> = (0..800).map(|_| machine.board.sound(1)).collect();
    let on = levels.iter().filter(|&&level| level > 0.0).count();
    assert_eq!(on, 400);
    let status = machine.board.read_register(0x5015, &machine.ppu);
    assert_eq!(status, Some(1));
    machine.write(&[(0x5015, 0), (0x5011, 255)]);
    assert_eq!(machine.board.sound(10), 0.5);
}

/// Send bits to the EEPROM of a Bandai board, as a program does
struct Eeprom<'a> {
    machine: &'a mut Machine,
}

impl Eeprom<'_> {
    fn lines(&mut self, clock: bool, data: bool) {
        let value = (clock as u8) << 5 | (data as u8) << 6;
        self.machine.write(&[(0x800D, value)]);
    }

    fn start(&mut self) {
        for (clock, data) in [(false, true), (true, true), (true, false), (false, false)] {
            self.lines(clock, data);
        }
    }

    fn stop(&mut self) {
        for (clock, data) in [(false, false), (true, false), (true, true)] {
            self.lines(clock, data);
        }
    }

    fn bit(&mut self, data: bool) -> bool {
        self.lines(false, data);
        self.lines(true, data);
        // Let go of the data line, and read
        let read = matches!(
            self.machine.board.low(0x6000),
            Low::Bits {
                value: 0x10,
                mask: 0x10
            }
        );
        self.lines(false, data);
        read
    }

    fn send(&mut self, byte: u8, lowest_first: bool) {
        for place in 0..8 {
            let place = if lowest_first { place } else { 7 - place };
            self.bit(byte >> place & 1 != 0);
        }
        assert!(!self.bit(true), "the chip confirms {byte:02X}");
    }

    fn receive(&mut self, lowest_first: bool) -> u8 {
        let byte = (0..8).fold(0, |byte, place| {
            let place = if lowest_first { place } else { 7 - place };
            byte | (self.bit(true) as u8) << place
        });
        self.bit(true);
        byte
    }
}

#[test]
fn bandai_boards_select_banks_and_count_cycles() {
    // The registers are at $6000 with FCG-1/2 and at $8000 with LZ93D50
    for (submapper, base, other) in [(4, 0x6000, 0x8000), (5, 0x8000, 0x6000)] {
        let mut machine = Machine::new(16, submapper, 256, 256);
        for register in 0..8 {
            machine.write(&[(base + register, 0x50 + register as u8)]);
        }
        machine.write(&[(base + 8, 5), (base + 9, 1), (other + 8, 9)]);
        assert_eq!(machine.prg(), [10, 11, 30, 31]);
        assert_eq!(machine.chr(), chr_8k(10));
        assert_eq!(machine.ppu.get_mirroring(), Mirroring::Horizontal);
        machine.write(&[(base + 0xB, 0x34), (base + 0xC, 0x12), (base + 0xA, 1)]);
        assert_eq!(machine.cycles_to_irq(), 0x1235);
        machine.write(&[(base + 0xA, 0)]);
        assert!(!machine.board.irq());
    }
    // Without a submapper it can be either
    let mut machine = Machine::new(16, 0, 256, 256);
    machine.write(&[(0x6008, 2)]);
    assert_eq!(machine.prg()[0], 4);
    machine.write(&[(0x8008, 3)]);
    assert_eq!(machine.prg()[0], 6);
    // Only LZ93D50 has a latch
    machine.write(&[(0x800B, 100), (0x800C, 0), (0x800A, 1), (0x800B, 5)]);
    assert_eq!(machine.cycles_to_irq(), 101);
    machine.write(&[(0x600B, 100), (0x600C, 0), (0x600A, 1), (0x600B, 5)]);
    assert_eq!(machine.cycles_to_irq(), 6);
}

#[test]
fn bandai_boards_have_an_eeprom() {
    let mut machine = Machine::new(16, 0, 256, 256);
    let mut eeprom = Eeprom {
        machine: &mut machine,
    };
    eeprom.start();
    for byte in [0xA0, 0x21, 0x5A] {
        eeprom.send(byte, false);
    }
    eeprom.stop();
    eeprom.start();
    eeprom.send(0xA0, false);
    eeprom.send(0x21, false);
    eeprom.start();
    eeprom.send(0xA1, false);
    assert_eq!(eeprom.receive(false), 0x5A);
    eeprom.stop();
    assert_eq!(machine.board.eeprom().unwrap()[0x21], 0x5A);
    assert_eq!(machine.board.eeprom().unwrap().len(), 0x100);

    let mut machine = Machine::new(159, 0, 256, 256);
    let mut eeprom = Eeprom {
        machine: &mut machine,
    };
    eeprom.start();
    eeprom.send(0x21, true);
    eeprom.send(0x5A, true);
    eeprom.stop();
    eeprom.start();
    eeprom.send(0x21 | 0x80, true);
    assert_eq!(eeprom.receive(true), 0x5A);
    eeprom.stop();
    assert_eq!(machine.board.eeprom().unwrap().len(), 0x80);

    // FCG-1/2 has none, nor a board whose header leaves it out
    for submapper in [4, 5] {
        let machine = Machine::new(16, submapper, 256, 256);
        assert!(machine.board.eeprom().is_none());
        assert_eq!(machine.board.low(0x6000), Low::Nothing);
    }
}

#[test]
fn bandai_board_with_ram_has_twice_the_program() {
    // Old headers give it as mapper 16
    for mapper in [16, 153] {
        let mut machine = Machine::new(mapper, 0, 512, 0);
        machine.write(&[(0x8008, 3)]);
        assert_eq!(machine.prg(), [6, 7, 30, 31]);
        machine.write(&[(0x8000, 1)]);
        assert_eq!(machine.prg(), [38, 39, 62, 63]);
        assert_eq!(machine.board.low(0x6000), Low::Nothing);
        machine.write(&[(0x800D, 0x20)]);
        assert_eq!(machine.board.low(0x6000), Low::Ram(0));
    }
}

#[test]
fn namco163_selects_banks_and_protects_ram() {
    let mut machine = Machine::new(19, 0, 256, 224);
    assert_eq!(machine.prg()[3], 31);
    machine.write(&[(0xE000, 0x43), (0xE800, 0xC5), (0xF000, 7)]);
    assert_eq!(machine.prg(), [3, 5, 7, 31]);
    for window in 0..8 {
        machine.write(&[(0x8000 + window * 0x800, 0x40 + window as u8)]);
    }
    assert_eq!(machine.chr(), chr_8k(8));
    machine.write(&[(0xF800, 0x4D)]);
    let low = [0x6000, 0x6800, 0x7000, 0x7800].map(|address| machine.board.low(address));
    let (open, locked) = (Low::Ram(0), Low::ReadOnlyRam(0));
    assert_eq!(
        low,
        [Low::ReadOnlyRam(0), open, locked, Low::ReadOnlyRam(0)]
    );
    machine.write(&[(0xF800, 0x00)]);
    assert_eq!(machine.board.low(0x6800), Low::ReadOnlyRam(0));
}

#[test]
fn namco163_counts_cycles_up() {
    let mut machine = Machine::new(19, 0, 256, 128);
    machine.write(&[(0x5000, 0xF0), (0x5800, 0xFF)]);
    assert_eq!(machine.cycles_to_irq(), 15);
    // It stays at the end until a write
    machine.board.clock(1000);
    let read = |machine: &mut Machine, address| machine.board.read_register(address, &machine.ppu);
    assert_eq!(read(&mut machine, 0x5000), Some(0xFF));
    assert_eq!(read(&mut machine, 0x5800), Some(0xFF));
    assert!(machine.board.irq());
    machine.write(&[(0x5800, 0)]);
    assert!(!machine.board.irq());
    machine.board.clock(1000);
    assert_eq!(read(&mut machine, 0x5000), Some(0xFF));
}

#[test]
fn namco163_mixes_nametables_and_patterns() {
    let mut machine = Machine::new(19, 0, 256, 128);
    machine.ppu.clear_first_frame_lock();
    let at = |machine: &mut Machine, address: u16| {
        machine.ppu.write_register(0x2006, (address >> 8) as u8);
        machine.ppu.write_register(0x2006, address as u8);
    };
    let read = |machine: &mut Machine, address: u16| {
        at(machine, address);
        machine.ppu.read_register(0x2007);
        machine.ppu.read_register(0x2007)
    };
    let write = |machine: &mut Machine, address: u16, value: u8| {
        at(machine, address);
        machine.ppu.write_register(0x2007, value);
    };
    // Patterns from the second screen, and a nametable from bank 9
    machine.write(&[(0x9000, 0xE1), (0xC000, 9), (0xC800, 0xE1), (0xD000, 0xE0)]);
    assert_eq!(read(&mut machine, 0x2000), 9);
    write(&mut machine, 0x2000, 0x55);
    assert_eq!(read(&mut machine, 0x2000), 9, "it is ROM");
    write(&mut machine, 0x2401, 0x66);
    assert_eq!(read(&mut machine, 0x0801), 0x66);
    write(&mut machine, 0x0802, 0x77);
    assert_eq!(read(&mut machine, 0x2402), 0x77);
    assert_eq!(read(&mut machine, 0x2802), 0, "the other screen");
    // It is still there after other banks were shown
    machine.write(&[(0xE800, 0x40)]);
    assert_eq!(read(&mut machine, 0x0801), 0);
    machine.write(&[(0xE800, 0x00)]);
    assert_eq!(read(&mut machine, 0x0801), 0x66);
}

#[test]
fn namco163_plays_waves() {
    let mut machine = Machine::new(19, 3, 256, 128);
    // A square wave of 16 samples in the last channel, one of 1 at a time
    machine.write(&[(0xF800, 0x80)]);
    machine.write(&[(0x4800, 0xFF); 4]);
    machine.write(&[(0x4800, 0x00); 4]);
    machine.write(&[(0xF800, 0xF8)]);
    let length = 0x100 - 16;
    for value in [0, 0, 0x80, 0, length as u8, 0, 0, 0x0F] {
        machine.write(&[(0x4800, value)]);
    }
    let levels: Vec<f64> = (0..15 * 64).map(|_| machine.board.sound(1)).collect();
    let high = levels.iter().filter(|&&level| level > 0.0).count();
    assert_eq!(high, 15 * 32);
    // 12 dB louder than a pulse of the console
    let range = levels[0].max(levels[1]) - levels.iter().fold(0.0, |low: f64, &l| low.min(l));
    assert!((range - 0.6).abs() < 0.01, "{range}");
    // What the chip changes by itself is not a reason to save
    let ram = machine.board.chip_ram().unwrap();
    machine.board.sound(100);
    assert_eq!(machine.board.chip_ram().unwrap(), ram);
    assert_eq!(ram[..8], [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]);
    machine.write(&[(0xE000, 0x40)]);
    assert_eq!(machine.board.sound(100), 0.0);
}

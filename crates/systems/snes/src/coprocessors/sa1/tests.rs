use super::*;
use emu_core::cpu_65c816::Memory65c816;

const RAM_SIZE: usize = 0x8000;

/// 8 MB, where each 1 MB block starts with its number. The program of the SA-1
/// is at $00:8100, and its interrupts write to I-RAM: NMI 1 at $3010, IRQ 1 at $3011.
fn chip(program: &[u8]) -> Sa1 {
    let mut rom = vec![0; 0x80_0000];
    for (number, block) in rom.chunks_mut(0x10_0000).enumerate() {
        block[0] = number as u8;
    }
    rom[0x100..0x100 + program.len()].copy_from_slice(program);
    // INC $3010, RTI and INC $3011, LDA #$F0, STA $220B, RTI
    rom[0x200..0x204].copy_from_slice(&[0xEE, 0x10, 0x30, 0x40]);
    let irq = [0xEE, 0x11, 0x30, 0xA9, 0xF0, 0x8D, 0x0B, 0x22, 0x40];
    rom[0x300..0x309].copy_from_slice(&irq);
    let mut chip = Sa1::new(rom, RAM_SIZE, 262);
    for (register, value) in [
        (0x2204, 0x81),
        (0x2206, 0x82),
        (0x2208, 0x83),
        (0x2226, 0x80),
        (0x2229, 0xFF),
    ] {
        chip.write(register, value);
    }
    chip.sa1().write(0x222A, 0xFF);
    chip
}

impl Sa1 {
    /// The chip as its own CPU sees it
    fn sa1(&mut self) -> &mut Sa1Memory {
        &mut self.cpu.memory
    }

    fn sa1_write16(&mut self, addr: u32, value: u16) {
        for (n, byte) in (0..).zip(value.to_le_bytes()) {
            self.sa1().write(addr + n, byte);
        }
    }

    fn result(&mut self) -> u64 {
        (0..5).fold(0, |sum, n| {
            sum | u64::from(self.sa1().read(0x2306 + n)) << (n * 8)
        })
    }
}

#[test]
fn processor_starts_from_its_register_and_answers() {
    // LDA $2301, STA $3000, LDA #$85, STA $2209, STP
    let program = [
        0xAD, 0x01, 0x23, 0x8D, 0x00, 0x30, 0xA9, 0x85, 0x8D, 0x09, 0x22, 0xDB,
    ];
    let mut chip = chip(&program);
    chip.tick(1000);
    assert_eq!(chip.read(0x3000), 0);
    // Held by the wait bit
    chip.write(0x2200, 0x43);
    chip.tick(1000);
    assert_eq!(chip.read(0x3000), 0);
    chip.write(0x2200, 0x03);
    chip.tick(1000);
    assert_eq!(chip.read(0x3000), 0x03);

    // The answer comes with an interrupt
    assert_eq!(chip.read(0x2300), 0x85);
    assert!(!chip.irq_line());
    chip.write(0x2201, 0x80);
    assert!(chip.irq_line());
    chip.write(0x2202, 0x80);
    assert!(!chip.irq_line());
    assert_eq!(chip.read(0x2300), 0x05);
}

#[test]
fn interrupts_reach_the_processor() {
    // LDA #$90, STA $220A, CLI, BRA *
    let program = [0xA9, 0x90, 0x8D, 0x0A, 0x22, 0x58, 0x80, 0xFE];
    let mut chip = chip(&program);
    chip.write(0x2200, 0x00);
    chip.tick(200);
    for _ in 0..2 {
        chip.write(0x2200, 0x90);
        chip.tick(1000);
    }
    // One for each request
    assert_eq!((chip.read(0x3010), chip.read(0x3011)), (2, 2));
}

#[test]
fn an_interrupt_ends_wai() {
    // LDA #$80, STA $220A, WAI, INC $3000, BRA *
    let program = [
        0xA9, 0x80, 0x8D, 0x0A, 0x22, 0xCB, 0xEE, 0x00, 0x30, 0x80, 0xFE,
    ];
    let mut chip = chip(&program);
    chip.write(0x2200, 0x00);
    chip.tick(1000);
    assert_eq!(chip.read(0x3000), 0);
    chip.write(0x2200, 0x80);
    chip.tick(1000);
    // The I flag is set, so the program goes on without the handler
    assert_eq!((chip.read(0x3000), chip.read(0x3011)), (1, 0));
}

#[test]
fn timer_interrupts_once_a_line_or_frame() {
    for (mode, clocks, expected) in [
        (0x00, 262 * 1364, 0),
        (0x01, 1364 * 10, 10),
        (0x02, 262 * 1364 * 2, 2),
        (0x03, 262 * 1364 * 2, 2),
        (0x81, 2048 * 10, 10),
        (0x82, 512 * 2048, 1),
    ] {
        // LDA #$40, STA $220A, CLI, BRA *
        let mut chip = chip(&[0xA9, 0x40, 0x8D, 0x0A, 0x22, 0x58, 0x80, 0xFE]);
        chip.sa1().write(0x2210, mode);
        chip.sa1_write16(0x2212, 100);
        chip.sa1_write16(0x2214, 50);
        chip.write(0x2200, 0x00);
        for _ in 0..clocks / 4 {
            chip.tick(4);
        }
        assert_eq!(chip.read(0x3011), expected, "mode {mode:02X}");
    }
}

#[test]
fn timer_is_read_in_dots_and_lines() {
    let mut chip = chip(&[]);
    chip.tick(300 * 4 + 1364 * 260);
    // Dot 300 of line 260
    let position: Vec<u8> = (0x2302..=0x2305).map(|r| chip.sa1().read(r)).collect();
    assert_eq!(position, [44, 1, 4, 1]);
}

#[test]
fn rom_banks_can_be_chosen() {
    let mut chip = chip(&[]);
    let areas = [0x00_8000, 0x20_8000, 0x80_8000, 0xA0_8000];
    let banks = [0xC0_0000, 0xD0_0000, 0xE0_0000, 0xF0_0000];
    for n in 0..4 {
        assert_eq!(chip.read(areas[n]), n as u8);
        assert_eq!(chip.read(banks[n]), n as u8);
        // The large area always follows the register, the small one only with bit 7
        chip.write(0x2220 + n as u32, 0x07);
        assert_eq!((chip.read(areas[n]), chip.read(banks[n])), (n as u8, 7));
        chip.write(0x2220 + n as u32, 0x86);
        assert_eq!((chip.read(areas[n]), chip.read(banks[n])), (6, 6));
        assert_eq!(chip.sa1().read(areas[n]), 6);
    }
}

#[test]
fn each_processor_has_a_window_to_battery_ram() {
    let mut chip = chip(&[]);
    chip.write(0x2224, 1);
    chip.sa1().write(0x2225, 2);
    chip.write(0x6005, 0x11);
    chip.sa1().write(0x6005, 0x22);
    assert_eq!(chip.read(0x40_2005), 0x11);
    assert_eq!(chip.sa1().read(0x40_4005), 0x22);
    // Mirrored
    assert_eq!(chip.read(0x4F_2005), 0x11);
}

#[test]
fn bitmap_view_has_an_address_for_each_pixel() {
    let mut chip = chip(&[]);
    chip.sa1().write(0x60_0002, 0xFA);
    chip.sa1().write(0x60_0003, 0x05);
    assert_eq!(chip.read(0x40_0001), 0x5A);
    chip.sa1().write(0x223F, 0x80);
    let pixels: Vec<u8> = (4..8).map(|n| chip.sa1().read(0x60_0000 + n)).collect();
    assert_eq!(pixels, [2, 2, 1, 1]);
    // The window can show the same
    chip.sa1().write(0x2225, 0x80);
    chip.sa1().write(0x6007, 0x03);
    assert_eq!(chip.read(0x40_0001), 0xDA);
}

#[test]
fn internal_ram_is_protected_in_blocks() {
    let mut chip = chip(&[]);
    chip.write(0x2229, 0x02);
    chip.sa1().write(0x222A, 0x01);
    for addr in [0x3000, 0x3100] {
        chip.write(addr, 0x11);
    }
    assert_eq!((chip.read(0x3000), chip.read(0x80_3100)), (0, 0x11));
    for addr in [0x3000, 0x3100] {
        chip.sa1().write(addr, 0x22);
    }
    // The SA-1 has it at $0000 too
    assert_eq!(
        (chip.sa1().read(0x0000), chip.sa1().read(0x0100)),
        (0x22, 0x11)
    );
}

#[test]
fn battery_ram_is_protected_until_a_processor_opens_it() {
    let mut chip = chip(&[]);
    chip.write(0x2226, 0x00);
    chip.write(0x2228, 0x01);
    for (addr, value) in [(0x40_01FF, 0), (0x40_0200, 0x42)] {
        chip.write(addr, 0x42);
        assert_eq!(chip.read(addr), value);
    }
    chip.sa1().write(0x2227, 0x80);
    chip.write(0x40_01FF, 0x42);
    assert_eq!(chip.read(0x40_01FF), 0x42);
}

#[test]
fn arithmetic() {
    let mut chip = chip(&[]);
    let mut calculate = |mode: u8, a: i32, b: i32| {
        chip.sa1().write(0x2250, mode);
        chip.sa1_write16(0x2251, a as u16);
        chip.sa1_write16(0x2253, b as u16);
        chip.result()
    };
    let quotient =
        |quotient: i16, remainder: u16| u64::from(remainder) << 16 | u64::from(quotient as u16);
    assert_eq!(calculate(0, -300, 200), u64::from(-60000i32 as u32));
    assert_eq!(calculate(1, 100, 7), quotient(14, 2));
    // The divisor has no sign, and the remainder is never negative
    assert_eq!(calculate(1, -100, 7), quotient(-15, 5));
    assert_eq!(calculate(1, 100, 0xFFFF), quotient(0, 100));
    assert_eq!(calculate(1, 100, 0), quotient(-1, 100));
    assert_eq!(calculate(1, -100, 0), quotient(1, 100));

    // The sum goes on until $2250 is written
    assert_eq!(calculate(2, 1000, 1000), 1_000_000);
    chip.sa1_write16(0x2251, 2);
    chip.sa1_write16(0x2253, 3);
    assert_eq!(chip.result(), 1_000_006);
    assert_eq!(chip.sa1().read(0x230B), 0);
}

#[test]
fn bit_streams() {
    let mut chip = chip(&[]);
    for (n, value) in [0x21, 0x43, 0x65, 0x87].into_iter().enumerate() {
        chip.write(0x40_0000 + n as u32, value);
    }
    let start = |chip: &mut Sa1| {
        for (register, value) in [(0x2259, 0x00), (0x225A, 0x00), (0x225B, 0x40)] {
            chip.sa1().write(register, value);
        }
    };
    let next = |chip: &mut Sa1| chip.sa1().read(0x230C) & 0x0F;

    // Goes on when the high byte is read
    chip.sa1().write(0x2258, 0x84);
    start(&mut chip);
    let mut read = vec![];
    for _ in 0..8 {
        read.push(next(&mut chip));
        chip.sa1().read(0x230D);
    }
    assert_eq!(read, [1, 2, 3, 4, 5, 6, 7, 8]);

    // Goes on when $2258 is written
    start(&mut chip);
    chip.sa1().read(0x230D);
    chip.sa1().read(0x230D);
    start(&mut chip);
    chip.sa1().write(0x2258, 0x04);
    assert_eq!(next(&mut chip), 2);
    assert_eq!(next(&mut chip), 2);
}

/// Set up a transfer: control, source, destination and count
fn set_dma(chip: &mut Sa1, control: u8, source: u32, count: u16) {
    chip.sa1().write(0x2230, control);
    for n in 0..3 {
        chip.sa1().write(0x2232 + n, (source >> (n * 8)) as u8);
    }
    chip.sa1_write16(0x2238, count);
}

#[test]
fn dma_copies_between_memories() {
    let mut chip = chip(&[1, 2, 3, 4]);
    set_dma(&mut chip, 0x80, 0x00_8100, 4);
    chip.sa1_write16(0x2235, 0x0020);
    assert_eq!([0, 3, 4].map(|n| chip.read(0x3020 + n)), [1, 4, 0]);
    assert_eq!(chip.sa1().read(0x2301), 0x20);

    // To BW-RAM it starts with the bank
    set_dma(&mut chip, 0x86, 0x00_0020, 4);
    chip.sa1_write16(0x2235, 0x1000);
    assert_eq!(chip.read(0x40_1000), 0);
    chip.sa1().write(0x2237, 0x40);
    assert_eq!([0, 3, 4].map(|n| chip.read(0x40_1000 + n)), [1, 4, 0]);
}

/// The first line of a tile with pixels 0 to 7 has these four bit planes
const PLANES: [u8; 4] = [0b0101_0101, 0b0011_0011, 0b0000_1111, 0];

#[test]
fn bitmaps_in_battery_ram_are_read_as_tiles() {
    let mut chip = chip(&[]);
    // Four bits per pixel, two tiles wide. The second tile has the pixels.
    for (n, value) in [0x10, 0x32, 0x54, 0x76].into_iter().enumerate() {
        chip.write(0x40_0004 + n as u32, value);
        // And its last line
        chip.write(0x40_0000 + 7 * 8 + 4 + n as u32, value);
    }
    chip.write(0x2231, 0x05);
    set_dma(&mut chip, 0xB0, 0x40_0000, 0);
    chip.sa1_write16(0x2235, 0x0100);
    assert_eq!(chip.read(0x2300), 0x20);

    let tiles: Vec<u8> = (0..64).map(|n| chip.read(0x40_0000 + n)).collect();
    assert_eq!(tiles[..32], [0; 32]);
    for line in [0, 7] {
        let line = 32 + line * 2;
        let planes = [line, line + 1, line + 16, line + 17].map(|n| tiles[n]);
        assert_eq!(planes, PLANES);
    }
    // Then the bitmap is there again
    chip.write(0x2231, 0x85);
    assert_eq!(chip.read(0x40_0005), 0x32);
}

#[test]
fn pixels_in_registers_become_tiles() {
    let mut chip = chip(&[]);
    chip.sa1().write(0x2231, 0x01);
    set_dma(&mut chip, 0xA0, 0, 0);
    chip.sa1_write16(0x2235, 0x0100);
    // Two tiles of eight lines. The registers have room for two lines.
    for line in 0..16 {
        for x in 0..8 {
            chip.sa1().write(0x2240 + line % 2 * 8 + x, x as u8);
        }
    }
    for tile in [0x3100, 0x3120] {
        for line in 0..8 {
            let line = tile + line * 2;
            let planes = [line, line + 1, line + 16, line + 17].map(|addr| chip.read(addr));
            assert_eq!(planes, PLANES);
        }
    }
}

#[test]
fn interrupt_vectors_of_the_snes_can_be_replaced() {
    let mut chip = chip(&[]);
    for (register, value) in [(0x220C, 0x1234), (0x220E, 0x5678)] {
        chip.sa1_write16(register, value);
    }
    let vector = |chip: &mut Sa1, addr| u16::from_le_bytes([chip.read(addr), chip.read(addr + 1)]);
    assert_eq!(
        (vector(&mut chip, 0xFFEA), vector(&mut chip, 0xFFEE)),
        (0, 0)
    );
    chip.sa1().write(0x2209, 0x50);
    assert_eq!(vector(&mut chip, 0xFFEA), 0x1234);
    assert_eq!(vector(&mut chip, 0xFFEE), 0x5678);
}

#[test]
fn states_of_another_board_change_nothing() {
    let mut chip = chip(&[]);
    chip.write(0x40_0000, 0x42);
    let state = chip.save_state().unwrap();
    let mut other = Sa1::new(vec![0; 0x8000], 0x2000, 262);
    assert!(other.load_state(&state).is_err());
    assert_eq!(other.read(0x40_0000), 0);
}
